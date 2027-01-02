//! Main GPUI application view (`MdViewApp`), actions, keybindings, async file loader,
//! frameless Zed-style titlebar & categorized menus, file browser, scrollbars,
//! text selection, Settings modal integration, and welcome showcase document.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, canvas, div, fill, list, point, prelude::*, px, rgba, size, transparent_black,
    uniform_list, AbsoluteLength, Action, AnyElement, App, Bounds, BoxShadow, ClipboardItem,
    Context, Corners, CursorStyle, Decorations, DefiniteLength, DispatchPhase, Element, ElementId,
    ExternalPaths, FocusHandle, Focusable, FontWeight, GlobalElementId, Hitbox, HitboxBehavior,
    Hsla, InspectorElementId, KeyBinding, KeyBindingContextPredicate, KeyDownEvent, LayoutId,
    Length, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathPromptOptions, Pixels, Point, ResizeEdge, SharedString, Size, Style, Task,
    Tiling, UniformListScrollHandle, WeakEntity, Window, WindowAppearance, WindowControlArea,
};
use mdview::config::{
    AppConfig, TextAntialiasing, DEFAULT_FONT_SIZE, DEFAULT_SIDEBAR_WIDTH, MAX_FONT_SIZE,
    MIN_FONT_SIZE,
};
use mdview::editor::{open_in_external_editor, validate_editor_command};
use mdview::keybindings::{keystroke_has_primary_modifier, KeyAction, Keybindings};
use mdview::markdown::{self, plain_text, Block, Document};
use mdview::theme::{Rgb, Theme, ThemeMode, ThemePreference};

use crate::about::{
    render_about_modal, render_shortcuts_modal, HelpModal, GITHUB_ISSUES_URL, GITHUB_REPO_URL,
};
use crate::diagram::{render_rich_block, RichRenderCache, RichRenderKey, RICH_RENDER_DPR};
use crate::icons::{icon_svg, Icon};
use crate::render::{
    hsla_from_rgb, render_block, CodeScrollHandleCache, HighlightCache, ImagePathCache,
    InlineRenderCache, RenderContext,
};
use crate::scrollbar::{
    HintedList, ListScrollbar, ScrollbarPalette, VerticalScrollbar, SCROLLBAR_TRACK_SIZE,
};
use crate::selectable_text::{SelectionChangeHandler, TextSelection};
use crate::settings::{
    render_settings_modal, EditorTestFeedback, SettingsCallbacks, SettingsKeyOutcome,
    SettingsKeyboardMode, SettingsState, SettingsTab,
};
use crate::watch::FileWatch;
use mdview::vault::{self, Snapshot};
#[path = "preview/mod.rs"]
mod preview;
use preview::Kind as Preview;
#[path = "workspace/mod.rs"]
mod workspace;
use workspace::{Navigation, OpenOutcome, Workspace};
pub(crate) use workspace::{PendingOpen, Session};

#[path = "folder.rs"]
mod folder;
use folder::FolderBrowser;

#[path = "search.rs"]
mod search;

actions!(
    mdview,
    [
        NewNote,
        NewFolder,
        SaveNote,
        CloseNote,
        SearchLibrary,
        Back,
        Forward,
        CycleView,
        Recovery,
        Find,
        OpenFile,
        EditFile,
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

fn boxed_action_for(action: KeyAction) -> Box<dyn Action> {
    match action {
        KeyAction::NewNote => Box::new(NewNote),
        KeyAction::NewFolder => Box::new(NewFolder),
        KeyAction::SaveNote => Box::new(SaveNote),
        KeyAction::CloseNote => Box::new(CloseNote),
        KeyAction::SearchLibrary => Box::new(SearchLibrary),
        KeyAction::Back => Box::new(Back),
        KeyAction::Forward => Box::new(Forward),
        KeyAction::CycleView => Box::new(CycleView),
        KeyAction::Recovery => Box::new(Recovery),
        KeyAction::Find => Box::new(Find),
        KeyAction::OpenFile => Box::new(OpenFile),
        KeyAction::EditFile => Box::new(EditFile),
        KeyAction::ReloadFile => Box::new(ReloadFile),
        KeyAction::ToggleOutline => Box::new(ToggleOutline),
        KeyAction::ToggleCodeWrap => Box::new(ToggleCodeWrap),
        KeyAction::ToggleTheme => Box::new(ToggleTheme),
        KeyAction::ToggleSettings => Box::new(ToggleSettings),
        KeyAction::ZoomIn => Box::new(ZoomIn),
        KeyAction::ZoomOut => Box::new(ZoomOut),
        KeyAction::ResetZoom => Box::new(ResetZoom),
        KeyAction::ScrollToTop => Box::new(ScrollToTop),
        KeyAction::ScrollToBottom => Box::new(ScrollToBottom),
        KeyAction::Quit => Box::new(Quit),
    }
}

/// Clears and dynamically binds all keyboard shortcuts for `mdview` from `keybindings`.
///
/// Keep plain navigation keys scoped to the viewer. Allow only selected modified
/// shortcuts while typing in Find or filtering fonts, never during shortcut recording.
pub fn bind_keys(cx: &mut App, keybindings: &Keybindings) {
    cx.clear_key_bindings();

    let is_macos = cfg!(target_os = "macos");
    let mdview_ctx = Some(Rc::new(
        KeyBindingContextPredicate::parse("MdView").expect("valid MdView key context"),
    ));
    let mdview_or_search_ctx = Some(Rc::new(
        KeyBindingContextPredicate::parse("MdView || SettingsSearch || DocumentFind || Writing")
            .expect("valid viewer and search key contexts"),
    ));

    let find_ctx = Some(Rc::new(
        KeyBindingContextPredicate::parse("MdView || DocumentFind || Writing")
            .expect("valid document find context"),
    ));
    let mut bindings = Vec::with_capacity(32);
    let mut push =
        |keystroke: &str, action: Box<dyn Action>, ctx: Option<Rc<KeyBindingContextPredicate>>| {
            if let Ok(binding) = KeyBinding::load(keystroke, action, ctx, false, None, cx) {
                bindings.push(binding);
            }
        };

    for &action in KeyAction::ALL {
        let keystroke = keybindings.binding(action, is_macos);
        let ctx = if matches!(
            action,
            KeyAction::Find
                | KeyAction::OpenFile
                | KeyAction::ReloadFile
                | KeyAction::NewNote
                | KeyAction::NewFolder
                | KeyAction::SaveNote
                | KeyAction::CloseNote
                | KeyAction::SearchLibrary
                | KeyAction::CycleView
                | KeyAction::Recovery
                | KeyAction::Back
                | KeyAction::Forward
                | KeyAction::ToggleOutline
        ) && keystroke_has_primary_modifier(keystroke)
        {
            find_ctx.clone()
        } else if matches!(action, KeyAction::Quit | KeyAction::ToggleSettings)
            && keystroke_has_primary_modifier(keystroke)
        {
            mdview_or_search_ctx.clone()
        } else {
            mdview_ctx.clone()
        };
        push(keystroke, boxed_action_for(action), ctx);
    }

    // Convenient secondary aliases preserved when the corresponding action uses its default
    // binding and the alias is not claimed by a user override.
    let zoom_plus = if is_macos { "cmd-+" } else { "ctrl-+" };
    if !keybindings.is_overridden(KeyAction::ZoomIn)
        && !keybindings.is_keystroke_in_use(zoom_plus, is_macos)
    {
        push(zoom_plus, Box::new(ZoomIn), mdview_ctx.clone());
    }
    if !keybindings.is_overridden(KeyAction::ScrollToTop)
        && !keybindings.is_keystroke_in_use("g", is_macos)
    {
        push("g", Box::new(ScrollToTop), mdview_ctx.clone());
    }
    if !keybindings.is_overridden(KeyAction::ScrollToBottom)
        && !keybindings.is_keystroke_in_use("shift-g", is_macos)
    {
        push("shift-g", Box::new(ScrollToBottom), mdview_ctx.clone());
    }

    // Fixed selection, scroll, and modal-dismissal shortcuts (skipping any key claimed by a
    // user override).
    let copy_key = if is_macos { "cmd-c" } else { "ctrl-c" };
    if !keybindings.is_keystroke_in_use(copy_key, is_macos) {
        push(copy_key, Box::new(CopySelection), mdview_ctx.clone());
    }
    for (ks, action) in [
        ("pagedown", Box::new(PageDown) as Box<dyn Action>),
        ("space", Box::new(PageDown) as Box<dyn Action>),
        ("pageup", Box::new(PageUp) as Box<dyn Action>),
        ("shift-space", Box::new(PageUp) as Box<dyn Action>),
        ("down", Box::new(ScrollLineDown) as Box<dyn Action>),
        ("j", Box::new(ScrollLineDown) as Box<dyn Action>),
        ("up", Box::new(ScrollLineUp) as Box<dyn Action>),
        ("k", Box::new(ScrollLineUp) as Box<dyn Action>),
    ] {
        if !keybindings.is_keystroke_in_use(ks, is_macos) {
            push(ks, action, mdview_ctx.clone());
        }
    }
    push("escape", Box::new(CloseDrawer), mdview_ctx);

    cx.bind_keys(bindings);
}

/// Built-in showcase available from Home and Help → Welcome Guide.
pub const WELCOME_MARKDOWN: &str = r#"# mdview

Your Markdown folder is your **personal knowledge base**. No import, server or proprietary notebook format.

Choose **Open Folder** on Home or drop a folder here. Pick a note to read, or press `Ctrl+N` / `Cmd+N` to start writing. **Shelf** lists pinned and recent paths on this device. Launch without a path to reopen the last window. An explicit file takes priority and starts loading while the window opens. If opening fails, **Dismiss** returns control to Home. Closing the empty window keeps your previous session. Only the selected file loads immediately. Turn this off under **Settings → General → Restore Session**.

## Working with notes

- **Read · Split · Source**: a single standalone note opens without a tab bar. In the compact tab bar, a line above the filename marks the current tab. With more than one file open, click the down arrow beside the tabs to switch files or save or close another note. Use the switch on the right to change views; in very narrow panes, click the single view icon to cycle. Choose **Split** for preview on the left and source on the right (preview above on narrow windows). Scroll either pane to guide the other. Split briefly waits for a pause in typing before refreshing the preview. Switching views or using Back and Forward keeps your reading position without moving an existing selection. Session restore remembers the top line in Source and Split. If you were at the end, a new editor starts typing after the last character. Source shows live lines and size; open the heading picker or return to Split or Read to refresh the preview. Unsaved notes show **M** in the sidebar and on tabs. Hover and click it to save that note without switching. **File → Save** or `Ctrl+S` / `Cmd+S` saves the current note, even while its preview is updating. You can keep typing during the write. If **M** remains after the save, save again to include those newer edits.
- **Find connections**: searches scan saved notes on demand without building a separate index. Click the magnifier beside **+** on the root folder to search file names and paths. Choose **View → Find in Files** to search the saved text of Markdown notes across the folder. The inline menu also offers Tags and Backlinks. An empty Name or Text field keeps the folder tree visible. In **Text**, turn off **Aa** to find `TIM1_CCR4` and `tim1_ccr4` together. Matches still show the original spelling. Use **Copy Markdown Link** in a file's menu to link it from the active note. Navigate with **View → Back / Forward** or `Alt+Left` and `Alt+Right`.
- **Collect material**: paste text into a writable `.md` note. On Windows, `Ctrl+V` converts supported web selections and spreadsheet tables to Markdown. Merged table cells fall back to plain text. Use `Ctrl+Shift+V` to skip conversion. Open its folder as a library to paste screenshots or drop local images. Drag a PDF into the source pane to insert a link. Only referenced attachments go into `assets/` on save. Open a saved PDF in the default reader from its file tab. Use the bottom-left table button in Split or Source for copied TSV cells (up to 10,000 cells and 1 MiB before and after conversion).
- **Recovery**: draft backups are queued after a 600 ms pause or 2 seconds of continuous input. Only Save updates the note. Backup timing for further edits restarts after Save finishes. **File → Recovery** groups Drafts, History and Trash by path. Expand a note for older copies. History shows pre-save versions, with times in UTC and changes in note size. **Dismiss** hides the earlier-draft reminder for this tab without deleting anything. Restore a copy to compare it with the original. On shutdown, the app tries to back up edits made during a save separately. These backups contain plaintext, not encrypted data.

[Keyboard Shortcuts](#keyboard-shortcuts) · [Syntax Highlighting](#syntax-highlighting) · [Tables & Lists](#tables--lists)

---

## Highlights

- **Light, Dark or System**: select **System** under **Options → Settings → Appearance** to follow your desktop. Toggling the theme manually pins a fixed palette.
- **Text antialiasing**: on Windows and Linux, compare **Auto**, **Grayscale** and **Subpixel** in **Settings → Appearance → Text Rendering**. The sample and open windows update immediately. Auto follows the platform; unsupported subpixel rendering falls back to grayscale. macOS uses native smoothing.
- **Read other files**: open TXT, source code, logs or configs as literal, searchable text. PNG, JPEG, GIF, WebP, BMP and simple self-contained SVG drawings open as still images. Unsupported SVG features fall back to literal source within the text preview limits. These tabs are read-only; use **File → Reload** to refresh them. Other formats such as PDF offer **Open with Default App**.
- **Browse a folder tree**: use **File → Open Folder…**, drop a directory or run `mdview ./docs`. Click the root to fold it. Unrelated open notes appear above the tree. Hidden and non-Markdown files are shown by default; select **Markdown Only** in **Settings → General** to filter them. Use the heading button on the right or **View → Jump to Heading** for chapters.
- **Find in document**: press `Ctrl+F` / `Cmd+F`, then `Enter` or `Shift+Enter` to move between highlighted matches. Click inside the underlined text to reposition the caret. During composition, `Enter` confirms the text and `Esc` cancels just the composition. Press `Esc` again to close Find.
- **Live reload**: saved notes refresh in place. Switching back to a recent note rechecks the file before reusing parsed content. Open tabs share a fixed parse budget; the cache keeps version details instead of a second copy of the source. If the disk version changes while you are writing, inspect it and save a copy or explicitly reload. A copy keeps your draft's BOM and line endings and requires a new name in the same folder. Unsaved text is never silently merged. If sync software blocks a save, check the original and recovery files before trying a regular local copy.
- **Virtualized rendering** via GPUI `ListState` with visible Zed-style scrollbars so multi-megabyte documents scroll smoothly.
- **External editor handoff**: open the active file in your preferred editor via **File → Edit in External Editor** or `Ctrl+E` / `Cmd+E`.
- **Quote alerts**: put `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]` or `> [!CAUTION]` on its own line before quoted text. Find and copy use the displayed title.
- **Common HTML labels**: <kbd>Ctrl</kbd> + <kbd>S</kbd>, <mark>important</mark>, V<sub>1</sub> and t<sup>2</sup>. Details and summaries stay expanded so their text is searchable.
- **Real text selection & copy**: drag across paragraphs, inline formulas, code and table cells, or Shift-click to extend. Double-click an inline equation to copy its Markdown math source. Hold near the top or bottom to scroll. Double-click words, triple-click paragraphs or code blocks, and copy with `Ctrl+C` / `Cmd+C`.
- **Source line numbers**: show or hide them in Settings → General → Rendering for both Split and Source. Both use a compact line index for notes up to 4 MiB.
- **On-demand syntax highlighting** reuses unchanged code when a note refreshes. Use horizontal scrolling and per-block or global soft-wrap (`Alt+Z`).
- **Custom typography, reading width & shortcuts**: configure fonts, theme, external editor, and custom keybindings in **Options → Settings** (`Ctrl+,` / `Cmd+,`).
- **0% idle CPU/GPU**: strictly event-driven rendering with background async file loading.

> **Tip:** Click the status bar controls in the bottom-right corner to toggle theme, code wrap, reading width, or font size instantly.
>
> > **Storage:** preferences, shelf and recovery use the separate `mdview-workspace` profile. Start with `mdview --legacy-profile` to access early builds' `mdview` data. Nothing is migrated automatically. Check **Help → About** for the active profile.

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
- [x] External editor integration and a resizable file sidebar. On macOS, the sidebar toggle sits to the right of the window controls.
- [x] In **Settings → Shortcuts**, scroll the list or drag its scrollbar and click a key combination to change it.

### Typography & Inline Formatting

Inline styles support **bold**, *italic*, ~~strikethrough~~, `inline_code()`, and links such as [GPUI](https://www.gpui.rs).

### Keyboard Shortcuts

| Action | Linux / Windows | macOS |
| :--- | :---: | ---: |
| Open file | `Ctrl+O` | `Cmd+O` |
| New note / folder | `Ctrl+N` / `Ctrl+Shift+N` | `Cmd+N` / `Cmd+Shift+N` |
| Save / Close tab | `Ctrl+S` / `Ctrl+W` | `Cmd+S` / `Cmd+W` |
| Back / Forward | `Alt+Left` / `Alt+Right` | `Alt+Left` / `Alt+Right` |
| Cycle reading views | `Ctrl+Shift+M` | `Cmd+Shift+M` |
| Recovery | `Ctrl+Shift+H` | `Cmd+Shift+H` |
| Edit in external editor | `Ctrl+E` | `Cmd+E` |
| Reload current file | `Ctrl+R` | `Cmd+R` |
| Find in document | `Ctrl+F` | `Cmd+F` |
| Find in files | `Ctrl+Shift+F` | `Cmd+Shift+F` |
| Next / previous match in Find | `Enter` / `Shift+Enter` | `Enter` / `Shift+Enter` |
| Copy selected text | `Ctrl+C` | `Cmd+C` |
| Toggle code line wrap | `Alt+Z` | `Alt+Z` |
| Toggle sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` |
| Open Settings modal | `Ctrl+,` | `Cmd+,` |
| Zoom In / Out / Reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | `Cmd+=` / `Cmd+-` / `Cmd+0` |
| Scroll to Top | `Home` / `g` | `Home` / `g` |
| Close menu / modal / selection | `Esc` | `Esc` |
| Quit | `Ctrl+Q` | `Cmd+Q` |

## Math & Diagrams

Inline math such as $E = mc^2$, $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$, and $\alpha + \beta \leq \gamma \in \mathbb{R}$ is typeset directly with RaTeX and baseline-aligned inside prose.

$$
\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}
$$

```mermaid
flowchart LR
    A[Markdown] --> B[Virtual List]
    B --> C[GPUI Pixels]
```
"#;

/// Single heading entry in the chapter picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub block_ix: usize,
    pub level: u8,
    pub title: String,
}

/// Classification of a clicked Markdown link destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Anchor(String),
    External(String),
    LocalFile {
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
    Options,
    Help,
}

/// Platform modifier label for fixed non-customizable menu shortcut hints (e.g. Copy).
#[inline]
const fn mod_key_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

const TITLEBAR_HEIGHT: f32 = 36.;
const STATUS_BAR_HEIGHT: f32 = 28.;
const TITLEBAR_GAP: f32 = 4.;
const SIDEBAR_TOGGLE_WIDTH: f32 = 28.;
const FILE_MENU_WIDTH: f32 = 42.;
const VIEW_MENU_WIDTH: f32 = 46.;
const OPTIONS_MENU_WIDTH: f32 = 60.;
const HELP_MENU_WIDTH: f32 = 44.;
const WIN_CTRL_WIDTH: f32 = 46.;
const MENU_DROPDOWN_WIDTH: f32 = 258.;
const CONTEXT_MENU_WIDTH: f32 = 252.;
const CONTEXT_MENU_HEIGHT: f32 = 294.;
const POPUP_VIEWPORT_MARGIN: f32 = 8.;
// Only the rule occupies layout space. The drag target straddles it.
const SIDEBAR_DIVIDER_WIDTH: f32 = 1.;
const SIDEBAR_RESIZE_HANDLE_WIDTH: f32 = 5.;
const STATUS_WIDTH_PRESETS: [f32; 4] = [720.0, 880.0, 1080.0, 1280.0];

/// Corner radius applied to untiled floating window corners under Linux CSD.
const CLIENT_SIDE_DECORATION_ROUNDING: Pixels = px(10.0);
/// Outer transparent inset reserved for Linux CSD drop shadow and edge-resize grab zones.
const CLIENT_SIDE_DECORATION_SHADOW: Pixels = px(10.0);
/// Crisp 1px outer frame border painted around untiled edges under Linux CSD.
const CLIENT_SIDE_DECORATION_BORDER: Pixels = px(1.0);

/// Computes outer corner radii for client-side decorated windows, keeping tiled/maximized corners square.
#[inline]
fn client_corner_radii(decorations: Decorations) -> Corners<Pixels> {
    match decorations {
        Decorations::Server => Corners::default(),
        Decorations::Client { tiling } => {
            let corner = |untiled: bool| {
                if untiled {
                    CLIENT_SIDE_DECORATION_ROUNDING
                } else {
                    px(0.0)
                }
            };
            Corners {
                top_left: corner(!tiling.top && !tiling.left),
                top_right: corner(!tiling.top && !tiling.right),
                bottom_left: corner(!tiling.bottom && !tiling.left),
                bottom_right: corner(!tiling.bottom && !tiling.right),
            }
        }
    }
}

/// Computes inner content corner radii inset by the 1px CSD border so titlebar/status bar corners fit flush.
#[inline]
fn inner_corner_radii(outer: Corners<Pixels>) -> Corners<Pixels> {
    let inset = |r: Pixels| {
        if r > CLIENT_SIDE_DECORATION_BORDER {
            r - CLIENT_SIDE_DECORATION_BORDER
        } else {
            px(0.0)
        }
    };
    Corners {
        top_left: inset(outer.top_left),
        top_right: inset(outer.top_right),
        bottom_left: inset(outer.bottom_left),
        bottom_right: inset(outer.bottom_right),
    }
}

/// Returns `(top, right, bottom, left)` logical pixel offsets from the window surface origin to `mdview-root`.
#[inline]
fn client_content_insets(decorations: Decorations) -> (f32, f32, f32, f32) {
    match decorations {
        Decorations::Server => (0.0, 0.0, 0.0, 0.0),
        Decorations::Client { tiling } => {
            let edge = f32::from(CLIENT_SIDE_DECORATION_SHADOW + CLIENT_SIDE_DECORATION_BORDER);
            (
                if tiling.top { 0.0 } else { edge },
                if tiling.right { 0.0 } else { edge },
                if tiling.bottom { 0.0 } else { edge },
                if tiling.left { 0.0 } else { edge },
            )
        }
    }
}

#[inline]
fn with_corner_radii<E: Styled>(element: E, radii: Corners<Pixels>) -> E {
    element
        .rounded_tl(radii.top_left)
        .rounded_tr(radii.top_right)
        .rounded_bl(radii.bottom_left)
        .rounded_br(radii.bottom_right)
}

fn window_csd_shadows() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 0.42,
        },
        offset: point(px(0.0), px(0.0)),
        blur_radius: CLIENT_SIDE_DECORATION_SHADOW / 2.0,
        spread_radius: px(0.0),
        inset: false,
    }]
}

fn resize_edge_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn resize_edge_bounds(
    edge: ResizeEdge,
    window_size: Size<Pixels>,
    shadow_size: Pixels,
) -> Bounds<Pixels> {
    // Extend corners 2px past the transparent shadow margin to kiss the outer arc of the 10px
    // rounded corner without overlapping the titlebar Close button interior.
    let corner_extent = shadow_size + px(2.0);
    let corner_size = size(corner_extent, corner_extent);
    match edge {
        ResizeEdge::Top => Bounds::new(Point::default(), size(window_size.width, shadow_size)),
        ResizeEdge::Bottom => Bounds::new(
            point(px(0.0), window_size.height - shadow_size),
            size(window_size.width, shadow_size),
        ),
        ResizeEdge::Left => Bounds::new(Point::default(), size(shadow_size, window_size.height)),
        ResizeEdge::Right => Bounds::new(
            point(window_size.width - shadow_size, px(0.0)),
            size(shadow_size, window_size.height),
        ),
        ResizeEdge::TopLeft => Bounds::new(Point::default(), corner_size),
        ResizeEdge::TopRight => Bounds::new(
            point(window_size.width - corner_size.width, px(0.0)),
            corner_size,
        ),
        ResizeEdge::BottomLeft => Bounds::new(
            point(px(0.0), window_size.height - corner_size.height),
            corner_size,
        ),
        ResizeEdge::BottomRight => Bounds::new(
            point(
                window_size.width - corner_size.width,
                window_size.height - corner_size.height,
            ),
            corner_size,
        ),
    }
}

/// Regions are yielded in hitbox registration order (edges first, corners last so corners win).
fn resize_edge_regions(
    window_size: Size<Pixels>,
    shadow_size: Pixels,
    tiling: Tiling,
) -> impl DoubleEndedIterator<Item = (Bounds<Pixels>, ResizeEdge)> {
    [
        (ResizeEdge::Top, !tiling.top),
        (ResizeEdge::Bottom, !tiling.bottom),
        (ResizeEdge::Left, !tiling.left),
        (ResizeEdge::Right, !tiling.right),
        (ResizeEdge::TopLeft, !tiling.top && !tiling.left),
        (ResizeEdge::TopRight, !tiling.top && !tiling.right),
        (ResizeEdge::BottomLeft, !tiling.bottom && !tiling.left),
        (ResizeEdge::BottomRight, !tiling.bottom && !tiling.right),
    ]
    .into_iter()
    .filter(|(_, enabled)| *enabled)
    .map(move |(edge, _)| (resize_edge_bounds(edge, window_size, shadow_size), edge))
}

fn resize_edge(
    pos: Point<Pixels>,
    shadow_size: Pixels,
    window_size: Size<Pixels>,
    tiling: Tiling,
) -> Option<ResizeEdge> {
    resize_edge_regions(window_size, shadow_size, tiling)
        .rfind(|(bounds, _)| bounds.contains(&pos))
        .map(|(_, edge)| edge)
}

/// Wraps the root application view with Linux client-side decorations (outer 1px border,
/// drop shadow, rounded corners, and edge/corner resize handles). On macOS, Windows, and
/// server-decorated Linux windows this is a transparent pass-through.
fn client_side_decorations(
    element: impl IntoElement,
    border_color: Hsla,
    window: &mut Window,
) -> gpui::Stateful<gpui::Div> {
    let decorations = window.window_decorations();
    let corner_radii = client_corner_radii(decorations);
    let is_resizable = !window.is_fullscreen();

    match decorations {
        Decorations::Client { .. } => {
            window.set_client_inset(CLIENT_SIDE_DECORATION_SHADOW);
            window.set_client_corner_radii(corner_radii);
        }
        Decorations::Server => {
            window.set_client_inset(px(0.0));
            window.set_client_corner_radii(Corners::default());
        }
    }

    div()
        .id("window-backdrop")
        .bg(transparent_black())
        .size_full()
        .map(|div| match decorations {
            Decorations::Server => div,
            Decorations::Client { tiling } => with_corner_radii(div, corner_radii)
                .when(!tiling.top, |div| div.pt(CLIENT_SIDE_DECORATION_SHADOW))
                .when(!tiling.bottom, |div| div.pb(CLIENT_SIDE_DECORATION_SHADOW))
                .when(!tiling.left, |div| div.pl(CLIENT_SIDE_DECORATION_SHADOW))
                .when(!tiling.right, |div| div.pr(CLIENT_SIDE_DECORATION_SHADOW))
                .when(is_resizable, |div| {
                    div.on_mouse_down(MouseButton::Left, move |ev, window, _| {
                        let size = window.viewport_size();
                        if let Some(edge) =
                            resize_edge(ev.position, CLIENT_SIDE_DECORATION_SHADOW, size, tiling)
                        {
                            window.start_window_resize(edge);
                        }
                    })
                }),
        })
        .child(
            div()
                .cursor(CursorStyle::Arrow)
                .size_full()
                .map(|div| match decorations {
                    Decorations::Server => div,
                    Decorations::Client { tiling } => with_corner_radii(div, corner_radii)
                        .border_color(border_color)
                        .when(!tiling.top, |div| {
                            div.border_t(CLIENT_SIDE_DECORATION_BORDER)
                        })
                        .when(!tiling.bottom, |div| {
                            div.border_b(CLIENT_SIDE_DECORATION_BORDER)
                        })
                        .when(!tiling.left, |div| {
                            div.border_l(CLIENT_SIDE_DECORATION_BORDER)
                        })
                        .when(!tiling.right, |div| {
                            div.border_r(CLIENT_SIDE_DECORATION_BORDER)
                        })
                        .when(!tiling.is_tiled(), |div| div.shadow(window_csd_shadows())),
                })
                .on_mouse_move(|_ev, _, cx| {
                    cx.stop_propagation();
                })
                .child(element),
        )
        .map(|div| match decorations {
            Decorations::Server => div,
            Decorations::Client { tiling } if is_resizable => div.child(
                canvas(
                    move |_bounds, window, _| {
                        let size = window.viewport_size();
                        resize_edge_regions(size, CLIENT_SIDE_DECORATION_SHADOW, tiling)
                            .map(|(bounds, edge)| {
                                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                                (hitbox, resize_edge_cursor(edge))
                            })
                            .collect::<Vec<_>>()
                    },
                    |_bounds, resize_hitboxes, window, _| {
                        for (hitbox, cursor) in resize_hitboxes {
                            window.set_cursor_style(cursor, &hitbox);
                        }
                    },
                )
                .size_full()
                .absolute(),
            ),
            Decorations::Client { .. } => div,
        })
}

/// Returns the next reading column width preset cycling through `720 → 880 → 1080 → 1280 → 720`.
#[inline]
fn next_content_width_preset(current: f32) -> f32 {
    for &preset in &STATUS_WIDTH_PRESETS {
        if preset > current + 1.0 {
            return preset;
        }
    }
    STATUS_WIDTH_PRESETS[0]
}

/// The native macOS buttons can reach x=72pt with our 12pt leading inset.
/// Leave another 12pt before the toggle's hit box, not just its icon.
const fn titlebar_controls_start(is_macos: bool) -> f32 {
    if is_macos {
        84.
    } else {
        10.
    }
}

/// Computes the un-clamped left edge `x` coordinate for a top-bar dropdown menu.
#[inline]
const fn menu_anchor_x(menu: TopMenu, is_macos: bool) -> f32 {
    let file_x = titlebar_controls_start(is_macos) + SIDEBAR_TOGGLE_WIDTH + TITLEBAR_GAP;
    let view_x = file_x + FILE_MENU_WIDTH + TITLEBAR_GAP;
    let options_x = view_x + VIEW_MENU_WIDTH + TITLEBAR_GAP;
    match menu {
        TopMenu::File => file_x,
        TopMenu::View => view_x,
        TopMenu::Options => options_x,
        TopMenu::Help => options_x + OPTIONS_MENU_WIDTH + TITLEBAR_GAP,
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

fn appearance_mode(appearance: WindowAppearance) -> ThemeMode {
    match appearance {
        WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
    }
}

/// Root GPUI view for `mdview`.
pub struct MdViewApp {
    config: AppConfig,
    theme: Theme,
    system_mode: ThemeMode,
    document: Arc<Document>,
    document_generation: u64,
    current_path: Option<PathBuf>,
    workspace: Workspace,
    outline: Arc<Vec<OutlineEntry>>,
    heading_anchors: Arc<HashMap<String, usize>>,
    list_state: ListState,
    estimated_item_height: f32,
    outline_scroll: UniformListScrollHandle,
    highlight_cache: Rc<RefCell<HighlightCache>>,
    inline_cache: Rc<RefCell<InlineRenderCache>>,
    text_selection: TextSelection,
    search: search::SearchState,
    code_scroll_handles: Rc<RefCell<CodeScrollHandleCache>>,
    code_wrap_overrides: Rc<RefCell<HashMap<usize, bool>>>,
    rich_render_cache: Rc<RefCell<RichRenderCache>>,
    rich_source_overrides: Rc<RefCell<HashSet<usize>>>,
    image_path_cache: Rc<RefCell<ImagePathCache>>,
    settings: SettingsState,
    open_menu: Option<TopMenu>,
    menu_opened_by_hover: Option<TopMenu>,
    context_menu: Option<Point<Pixels>>,
    show_font_popover: bool,
    active_help_modal: Option<HelpModal>,
    show_sidebar: bool,
    folder: Option<FolderBrowser>,
    preview: Option<Preview>,
    show_settings: bool,
    loading: bool,
    load_generation: u64,
    copied_code_group: Option<usize>,
    copied_rich_block: Option<usize>,
    copy_feedback_generation: u64,
    status_notice: Option<String>,
    status_notice_generation: u64,
    error_banner: Option<String>,
    focus_handle: FocusHandle,
    _load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    _notice_task: Option<Task<()>>,
    _copy_feedback_task: Option<Task<()>>,
}

#[derive(Clone)]
struct LoadedDocument {
    doc: Arc<Document>,
    outline: Arc<Vec<OutlineEntry>>,
    heading_anchors: Arc<HashMap<String, usize>>,
    estimated_item_height: f32,
    lines: Arc<Vec<usize>>,
}

impl LoadedDocument {
    fn read(path: &Path, font_size: f32, max_width: f32) -> std::io::Result<(Snapshot, Self)> {
        let snapshot = workspace::read_snapshot(path)?;
        let parsed = Self::parse(&snapshot.text, font_size, max_width);
        Ok((snapshot, parsed))
    }

    fn parse(raw: &str, font_size: f32, max_width: f32) -> Self {
        let (doc, lines) = markdown::parse_with_lines(raw);
        let (outline, heading_anchors) = build_outline(&doc);
        let estimated_item_height = doc.estimate_mean_block_height(font_size, max_width);
        Self {
            doc: Arc::new(doc),
            outline: Arc::new(outline),
            heading_anchors: Arc::new(heading_anchors),
            estimated_item_height,
            lines: Arc::new(lines),
        }
    }
}

// GPUI uses one text renderer preference for all windows. Mirror it in each
// window's config so another window saving preferences cannot undo the change.
struct TextRendering(TextAntialiasing);
impl gpui::Global for TextRendering {}

impl TextRendering {
    fn apply(preference: TextAntialiasing, cx: &mut App) {
        use gpui::TextRenderingMode;
        cx.set_text_rendering_mode(match preference {
            TextAntialiasing::Auto => TextRenderingMode::PlatformDefault,
            TextAntialiasing::Grayscale => TextRenderingMode::Grayscale,
            TextAntialiasing::Subpixel => TextRenderingMode::Subpixel,
        });
        cx.set_global(Self(preference));
    }
}

impl MdViewApp {
    /// Creates the root viewer entity, caching installed system fonts once and loading
    /// an explicit path, the last session or the library home.
    pub(crate) fn new(
        initial: Option<PendingOpen>,
        mut config: AppConfig,
        session: Option<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        bind_keys(cx, &config.keybindings);
        if crate::settings::HAS_TEXT_ANTIALIASING {
            if let Some(current) = cx.try_global::<TextRendering>() {
                config.text_antialiasing = current.0;
            } else {
                TextRendering::apply(config.text_antialiasing, cx);
            }
            cx.observe_global::<TextRendering>(|view, cx| {
                view.config.text_antialiasing = cx.global::<TextRendering>().0;
            })
            .detach();
        }
        let system_mode = appearance_mode(window.appearance());
        let theme = Theme::for_mode(config.theme_mode.resolve(system_mode));
        cx.observe_window_appearance(window, |this, window, cx| {
            let mode = appearance_mode(window.appearance());
            if this.system_mode == mode {
                return;
            }
            this.system_mode = mode;
            if this.config.theme_mode == ThemePreference::System {
                this.theme = Theme::for_mode(mode);
                cx.notify();
            } else if this.show_settings && this.settings.active_tab() == SettingsTab::Appearance {
                // Refresh just the System preview; never persist a window appearance change.
                cx.notify();
            }
        })
        .detach();
        let font_names = window.text_system().all_font_names();
        let mut settings = SettingsState::from_font_names(font_names);
        settings.sync_editor_command(&config.editor_command);

        // Parse the showcase only when requested, not on every startup.
        let initial_doc = Document {
            blocks: Vec::new(),
            title: None,
            stats: Default::default(),
        };

        let estimated_item_height =
            initial_doc.estimate_mean_block_height(config.font_size, config.content_max_width);
        let (outline, heading_anchors) = build_outline(&initial_doc);
        let list_state = ListState::new(initial_doc.blocks.len(), ListAlignment::Top, px(480.))
            .with_uniform_item_height(px(estimated_item_height));
        list_state.set_scroll_handler(cx.listener(|this, _, _, cx| this.preview_scrolled(cx)));
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut app = Self {
            config,
            theme,
            system_mode,
            document: Arc::new(initial_doc),
            document_generation: 0,
            current_path: None,
            workspace: Workspace::default(),
            outline: Arc::new(outline),
            heading_anchors: Arc::new(heading_anchors),
            list_state,
            estimated_item_height,
            outline_scroll: UniformListScrollHandle::new(),
            highlight_cache: Rc::new(RefCell::new(HighlightCache::new())),
            inline_cache: Rc::new(RefCell::new(InlineRenderCache::new())),
            text_selection: TextSelection::new(),
            search: search::SearchState::default(),
            code_scroll_handles: Rc::new(RefCell::new(CodeScrollHandleCache::new())),
            code_wrap_overrides: Rc::new(RefCell::new(HashMap::new())),
            rich_render_cache: Rc::new(RefCell::new(RichRenderCache::new())),
            rich_source_overrides: Rc::new(RefCell::new(HashSet::new())),
            image_path_cache: Rc::new(RefCell::new(ImagePathCache::new())),
            settings,
            open_menu: None,
            menu_opened_by_hover: None,
            context_menu: None,
            show_font_popover: false,
            active_help_modal: None,
            show_sidebar: false,
            folder: None,
            preview: None,
            show_settings: false,
            loading: false,
            load_generation: 0,
            copied_code_group: None,
            copied_rich_block: None,
            copy_feedback_generation: 0,
            status_notice: None,
            status_notice_generation: 0,
            error_banner: None,
            focus_handle,
            _load_task: None,
            watch_task: None,
            _notice_task: None,
            _copy_feedback_task: None,
        };

        app.init_shelf(cx);
        app.guard_window_close(window, cx);
        app.update_window_title(window);

        if let Some(pending) = initial {
            app.workspace.unfulfilled_launch = true;
            app.await_open(pending, Navigation::Open(None), window, cx);
        } else if let Some(session) = session {
            app.resume_session(session, window, cx);
        }

        app
    }

    /// Whether an idle home or guide window can receive an OS file-open event.
    pub fn is_showing_welcome(&self) -> bool {
        self.current_path.is_none() && self.folder.is_none() && !self.loading
    }

    /// Load a note or read-only file preview on the background executor.
    pub fn open_path(
        &mut self,
        path: PathBuf,
        anchor: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(path, Navigation::Open(anchor), window, cx);
    }

    fn navigate(
        &mut self,
        path: PathBuf,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_navigate(cx) {
            return;
        }
        let path = workspace::note_path(path);
        let draft = self.draft_for(&path, cx);
        let cached = if draft.is_some() || matches!(navigation, Navigation::Reload) {
            None
        } else {
            self.cached_parse(&path)
        };
        let pending = PendingOpen::queue(path, &self.config, draft, cached, cx);
        self.await_open(pending, navigation, window, cx);
    }

    fn await_open(
        &mut self,
        pending: PendingOpen,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PendingOpen { path, task: open } = pending;
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        self.loading = true;
        self.style_source(cx);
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

        // The window task owns the worker and rejects superseded requests.
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = open.await;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.load_generation != gen {
                    return;
                }
                view.loading = false;
                view.style_source(cx);
                match result {
                    Ok(OpenOutcome::Folder) => {
                        if view.current_path.is_none() && !view.home_visible() {
                            view.show_home(window, cx);
                        }
                        view.status_notice = None;
                        view.open_folder(path, cx);
                    }
                    Ok(OpenOutcome::File(opened)) => {
                        view.finish_file(path, opened, navigation, window, cx);
                    }
                    Err(err) => {
                        view.error_banner =
                            Some(format!("Could not open {}: {}", path.display(), err));
                        view.status_notice = Some("Open failed".to_string());
                    }
                }
                view.flush_recheck(window, cx);
                cx.notify();
            });
        });

        self._load_task = Some(task);
    }

    /// The task owns the native watch. Replacing it cancels both the subscription
    /// and any pending reload; changes during parsing coalesce into one more read.
    fn watch_file(
        &self,
        path: PathBuf,
        watch: FileWatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                if let Err(err) = watch.changed(cx.background_executor()).await {
                    let _ = this.update(cx, |view, cx| {
                        view.error_banner = Some(format!(
                            "Live reload stopped: {err}. Reload manually to retry."
                        ));
                        cx.notify();
                    });
                    break;
                }
                let Ok((font_size, max_width, epoch)) = this.read_with(cx, |view, _| {
                    (
                        view.config.font_size,
                        view.config.content_max_width,
                        view.workspace.epoch,
                    )
                }) else {
                    break;
                };
                let target = path.clone();
                let mut result = cx
                    .background_executor()
                    .spawn(async move { LoadedDocument::read(&target, font_size, max_width) })
                    .await;
                // Editors on Windows (or atomic-save races) can briefly hold an exclusive lock
                // or unlink the file mid-save; retry once before surfacing an error banner.
                if result.is_err() {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    let target = path.clone();
                    result = cx
                        .background_executor()
                        .spawn(async move { LoadedDocument::read(&target, font_size, max_width) })
                        .await;
                }
                let _ = this.update_in(cx, |view, window, cx| {
                    // Never supersede a user-initiated navigation or dismiss its UI.
                    if view.current_path.as_ref() != Some(&path) {
                        return;
                    }
                    if view.loading || view.workspace.busy || epoch != view.workspace.epoch {
                        view.queue_recheck(window, cx);
                        return;
                    }
                    match result {
                        Ok((snapshot, parsed)) => view.disk_changed(snapshot, parsed, window, cx),
                        Err(err) => {
                            view.mark_missing();
                            // Keep the last good document and continue watching for recreation.
                            view.error_banner =
                                Some(format!("Could not reload {}: {err}", path.display()));
                        }
                    }
                    cx.notify();
                });
            }
        })
    }

    fn open_preview_externally(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let Some(path) = self
            .current_path
            .clone()
            .filter(|_| !self.has_text_canvas())
        else {
            return;
        };
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { mdview::editor::open_with_system_app(&path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => view.set_transient_notice(format!("Opened {label} externally"), cx),
                    Err(err) => view.error_banner = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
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
        let same_doc = path.is_some() && path == self.current_path && self.has_text_canvas();
        let previous_scroll = same_doc.then(|| self.list_state.logical_scroll_top());

        if same_doc {
            self.highlight_cache
                .borrow_mut()
                .retain_unchanged(&self.document.blocks, &loaded.doc.blocks);
        } else {
            self.highlight_cache.borrow_mut().clear();
        }
        self.inline_cache.borrow_mut().clear();
        self.text_selection.clear();
        self.code_scroll_handles.borrow_mut().clear();
        self.code_wrap_overrides.borrow_mut().clear();
        if same_doc {
            self.rich_render_cache.borrow_mut().clear_pending();
        } else {
            self.rich_render_cache.borrow_mut().clear();
        }
        self.rich_source_overrides.borrow_mut().clear();
        self.image_path_cache.borrow_mut().clear();
        self.outline_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
        self.copied_code_group = None;
        self.copied_rich_block = None;
        self.error_banner = None;
        self.preview = None;
        self.current_path = path;
        self.workspace.reading = Default::default();
        self.workspace.preview_stale = false;
        self.workspace.preview_pending = None;
        self.workspace.lines = loaded.lines;
        self.estimated_item_height = estimated_h;

        let old_outline = std::mem::replace(&mut self.outline, loaded.outline);
        let old_anchors = std::mem::replace(&mut self.heading_anchors, loaded.heading_anchors);
        self.document_generation = self.document_generation.wrapping_add(1);
        let old_doc = std::mem::replace(&mut self.document, loaded.doc);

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

        if same_doc && self.search.open {
            self.run_search(false, cx);
        } else {
            self.search = search::SearchState::default();
        }

        if let Some(target_anchor) = anchor {
            if !self.scroll_to_anchor(target_anchor) {
                self.list_state.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            }
        } else if let Some(mut offset) = previous_scroll {
            offset.item_ix = offset.item_ix.min(block_count.saturating_sub(1));
            self.list_state.scroll_to(offset);
        } else {
            self.list_state.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
        }

        self.update_window_title(window);
    }

    /// Only font size and column width affect the off-screen estimate. For other
    /// rendering options remeasure without scanning the document text again.
    fn invalidate_document_layout(&mut self) {
        self.estimated_item_height = self
            .document
            .estimate_mean_block_height(self.config.font_size, self.config.content_max_width);
        let count = self.document.blocks.len();
        if count == 0 {
            return;
        }
        let mut scroll_top = self.list_state.logical_scroll_top();
        scroll_top.item_ix = scroll_top.item_ix.min(count.saturating_sub(1));
        self.list_state
            .reset_with_uniform_height(count, px(self.estimated_item_height));
        self.list_state.scroll_to(scroll_top);
    }

    fn update_window_title(&self, window: &mut Window) {
        let title = if let Some(path) = &self.current_path {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Document");
            let marker = if self.unsaved() { "* " } else { "" };
            format!("{marker}{name} — mdview")
        } else if let Some(doc_title) = &self.document.title {
            format!("{doc_title} — mdview")
        } else {
            "mdview".to_string()
        };
        window.set_window_title(&title);
    }

    /// Opens the native OS file picker and loads the selected file.
    pub fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open File".into()),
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
        self.request_reload(window, cx);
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

    /// Handles clicks on Markdown links (`#anchor`, external URLs and local files).
    pub fn handle_link(&mut self, raw_url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let base_dir = self
            .current_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok());

        match classify_link(raw_url, base_dir.as_deref()) {
            LinkTarget::Anchor(anchor) => {
                self.remember_jump(cx);
                if self.scroll_to_anchor(&anchor) {
                    self.preview_scrolled(cx);
                    self.set_transient_notice(format!("Jumped to #{anchor}"), cx);
                } else {
                    self.set_transient_notice(format!("Heading #{anchor} not found"), cx);
                }
                cx.notify();
            }
            LinkTarget::External(url) => {
                cx.open_url(&url);
            }
            LinkTarget::LocalFile { path, anchor } => {
                if self.pending_pdf(&path) {
                    self.set_transient_notice("Save the note before opening this PDF", cx);
                    return;
                }
                self.open_path(path, anchor, window, cx);
            }
            LinkTarget::Ignored => {}
        }
    }

    /// Jumps directly to `block_ix`, placing it crisply at the top of the document viewport.
    pub fn jump_to_block(&mut self, block_ix: usize, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.remember_jump(cx);
        if let Some(line) = self.workspace.lines.get(block_ix) {
            self.show_source_line(*line, cx);
        }
        self.list_state.scroll_to(ListOffset {
            item_ix: block_ix.min(self.document.blocks.len()),
            offset_in_item: px(0.),
        });
        self.preview_scrolled(cx);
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

    /// Schedules a one-shot 1.5-second timer to clear the copy checkmark indicator cleanly.
    fn schedule_copy_feedback_clear(&mut self, cx: &mut Context<Self>) {
        self.copy_feedback_generation = self.copy_feedback_generation.wrapping_add(1);
        let gen = self.copy_feedback_generation;
        self._copy_feedback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copy_feedback_generation == gen {
                    view.copied_code_group = None;
                    view.copied_rich_block = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Records the most recently copied code block group for crisp button feedback.
    pub fn mark_code_copied(&mut self, group_id: usize, cx: &mut Context<Self>) {
        self.copied_code_group = Some(group_id);
        self.copied_rich_block = None;
        self.schedule_copy_feedback_clear(cx);
        self.set_transient_notice("Copied code block to clipboard", cx);
        cx.notify();
    }

    /// Records the most recently copied LaTeX or Mermaid block for crisp button feedback.
    pub fn mark_rich_copied(&mut self, block_ix: usize, cx: &mut Context<Self>) {
        self.copied_rich_block = Some(block_ix);
        self.copied_code_group = None;
        self.schedule_copy_feedback_clear(cx);
        self.set_transient_notice("Copied source to clipboard", cx);
        cx.notify();
    }

    /// Toggles a single LaTeX or Mermaid block between `Preview` and raw `Source` view.
    pub fn toggle_rich_source_view(&mut self, block_ix: usize, cx: &mut Context<Self>) {
        let mut overrides = self.rich_source_overrides.borrow_mut();
        if !overrides.remove(&block_ix) {
            overrides.insert(block_ix);
        }
        drop(overrides);
        self.run_search(false, cx);
        self.list_state.remeasure_items(block_ix..(block_ix + 1));
        cx.notify();
    }

    /// Spawns one deduplicated background rasterization task for a visible LaTeX or Mermaid block.
    pub fn request_rich_render(
        &mut self,
        block_ix: usize,
        key: RichRenderKey,
        source: Arc<str>,
        cx: &mut Context<Self>,
    ) {
        let font_size = self.config.font_size;
        self.request_rich_render_sized(block_ix, key, source, font_size, cx);
    }

    /// Spawns a background rasterization task at an explicit logical `font_size` (used for inline
    /// math inside headings, paragraphs, and table cells).
    pub fn request_rich_render_sized(
        &mut self,
        block_ix: usize,
        key: RichRenderKey,
        source: Arc<str>,
        font_size: f32,
        cx: &mut Context<Self>,
    ) {
        // A → B → A may return the very same cached Arc. A result belongs
        // to the specific application of the document that requested it.
        let generation = self.document_generation;
        let theme = self.theme;
        let kind = key.kind;

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    render_rich_block(kind, &source, theme, font_size, RICH_RENDER_DPR)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if generation != view.document_generation {
                    return;
                }
                match result.and_then(|raster| raster.into_render_image()) {
                    Ok((image, logical_w, logical_h, baseline_px, pixel_bytes)) => {
                        view.rich_render_cache.borrow_mut().insert_ready(
                            key,
                            image,
                            logical_w,
                            logical_h,
                            baseline_px,
                            pixel_bytes,
                        );
                    }
                    Err(err) => {
                        view.rich_render_cache.borrow_mut().insert_error(key, err);
                    }
                }
                if block_ix < view.document.blocks.len() {
                    view.list_state.remeasure_items(block_ix..(block_ix + 1));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Enables or disables rendered display LaTeX math (`$$...$$` / ```` ```math ````).
    pub fn set_render_math(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.config.render_math == enabled {
            return;
        }
        self.config.render_math = enabled;
        self.rich_source_overrides.borrow_mut().clear();
        self.run_search(false, cx);
        self.list_state.remeasure();
        self.persist_config();
        self.set_transient_notice(
            if enabled {
                "LaTeX math rendering enabled"
            } else {
                "LaTeX math showing raw source"
            },
            cx,
        );
        cx.notify();
    }

    /// Enables or disables rendered Mermaid diagrams (```` ```mermaid ````).
    pub fn set_render_mermaid(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.config.render_mermaid == enabled {
            return;
        }
        self.config.render_mermaid = enabled;
        self.rich_source_overrides.borrow_mut().clear();
        self.run_search(false, cx);
        self.list_state.remeasure();
        self.persist_config();
        self.set_transient_notice(
            if enabled {
                "Mermaid diagram rendering enabled"
            } else {
                "Mermaid diagrams showing raw source"
            },
            cx,
        );
        cx.notify();
    }

    /// Shows or hides non-Markdown and hidden (dot-prefixed) entries in the sidebar.
    pub fn set_show_all_files(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.config.show_all_files == enabled {
            return;
        }
        self.config.show_all_files = enabled;
        self.refresh_folder_filter(cx);
        self.persist_config();
        self.set_transient_notice(
            if enabled {
                "Showing all files in sidebar"
            } else {
                "Showing Markdown files only"
            },
            cx,
        );
        cx.notify();
    }

    /// Toggles `show_all_files` from the Options menu.
    pub fn toggle_show_all_files(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.set_show_all_files(!self.config.show_all_files, cx);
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
        self.list_state.remeasure();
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
        self.set_theme_mode(ThemePreference::Fixed(self.theme.mode.toggle()), cx);
    }

    fn set_theme_mode(&mut self, preference: ThemePreference, cx: &mut Context<Self>) {
        if self.config.theme_mode == preference {
            return;
        }
        self.config.theme_mode = preference;
        self.theme = Theme::for_mode(preference.resolve(self.system_mode));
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
        self.list_state.remeasure();
        self.persist_config();
        cx.notify();
    }

    pub fn set_mono_font(&mut self, font: String, cx: &mut Context<Self>) {
        if self.config.mono_font == font {
            return;
        }
        self.config.mono_font = font;
        self.list_state.remeasure();
        self.persist_config();
        cx.notify();
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.dismiss_dropdowns_only();
        let prev = self.config.font_size;
        self.config.zoom_in();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.dismiss_dropdowns_only();
        let prev = self.config.font_size;
        self.config.zoom_out();
        if (self.config.font_size - prev).abs() > f32::EPSILON {
            self.invalidate_document_layout();
            self.persist_config();
            cx.notify();
        }
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.dismiss_dropdowns_only();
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
        self.menu_opened_by_hover = None;
        self.context_menu = None;
        self.show_font_popover = false;
    }

    fn dismiss_dropdowns_only(&mut self) {
        self.open_menu = None;
        self.menu_opened_by_hover = None;
        self.context_menu = None;
    }

    fn commit_pending_editor_input(&mut self) {
        let draft = self.settings.editor_input().trim().to_string();
        if draft != self.config.editor_command.trim() {
            self.config.editor_command = draft;
            self.persist_config();
        }
    }

    fn close_settings_quiet(&mut self) {
        if self.show_settings {
            self.commit_pending_editor_input();
        }
        self.show_settings = false;
        self.settings.reset_transient_focus();
    }

    fn toggle_top_menu(&mut self, menu: TopMenu, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.show_font_popover = false;
        if self.open_menu == Some(menu) {
            // If hovering across the titlebar just switched to this menu, keep it open on the
            // click that naturally follows instead of toggling it right back off.
            if self.menu_opened_by_hover.take() == Some(menu) {
                return;
            }
            self.open_menu = None;
        } else {
            self.menu_opened_by_hover = None;
            self.active_help_modal = None;
            self.close_settings_quiet();
            self.open_menu = Some(menu);
        }
        cx.notify();
    }

    fn hover_top_menu(&mut self, menu: TopMenu, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if self.open_menu.is_some() && self.open_menu != Some(menu) {
                self.open_menu = Some(menu);
                self.menu_opened_by_hover = Some(menu);
                cx.notify();
            }
        } else if self.menu_opened_by_hover == Some(menu) {
            self.menu_opened_by_hover = None;
        }
    }

    /// Launches the currently open file in the configured (or Auto) external text editor.
    pub fn edit_current_file(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let Some(path) = self.current_path.clone().filter(|_| self.has_text_canvas()) else {
            self.set_transient_notice("Open a text file to edit externally", cx);
            cx.notify();
            return;
        };
        match open_in_external_editor(&self.config.editor_command, &path) {
            Ok(editor_name) => {
                self.set_transient_notice(format!("Opened in {editor_name}"), cx);
            }
            Err(err) => {
                self.set_transient_notice(err, cx);
            }
        }
        cx.notify();
    }

    /// Updates and persists `AppConfig::editor_command`, synchronizing Settings draft state.
    pub fn set_editor_command(&mut self, command: String, cx: &mut Context<Self>) {
        let trimmed = command.trim().to_string();
        self.settings.set_editor_focused(false);
        if self.config.editor_command != trimmed {
            self.config.editor_command = trimmed.clone();
            self.persist_config();
        }
        self.settings
            .sync_editor_command(&self.config.editor_command);
        let label = if self.config.editor_command.is_empty() {
            "External editor set to Auto".to_string()
        } else {
            format!("External editor set to {}", self.config.editor_command)
        };
        self.set_transient_notice(label, cx);
        cx.notify();
    }

    /// Tests the current custom editor command draft and stores inline validation feedback.
    pub fn test_editor_command(&mut self, cx: &mut Context<Self>) {
        let draft = self.settings.editor_input().to_string();
        let feedback = match validate_editor_command(&draft) {
            Ok(msg) => EditorTestFeedback {
                ok: true,
                message: msg,
            },
            Err(err) => EditorTestFeedback {
                ok: false,
                message: err,
            },
        };
        self.settings.set_editor_feedback(Some(feedback));
        cx.notify();
    }

    /// Assigns a custom keyboard shortcut to `action`, re-binding GPUI immediately on success.
    pub fn assign_shortcut(&mut self, action: KeyAction, keystroke: &str, cx: &mut Context<Self>) {
        let is_macos = cfg!(target_os = "macos");
        match self.config.keybindings.set(action, keystroke, is_macos) {
            Ok(_) => {
                self.settings.set_recording_action(None);
                self.settings.set_shortcut_warning(None);
                bind_keys(cx, &self.config.keybindings);
                self.persist_config();
                self.set_transient_notice(
                    format!(
                        "{}: {}",
                        action.label(),
                        self.config.keybindings.display(action)
                    ),
                    cx,
                );
            }
            Err(err) => {
                self.settings.set_shortcut_warning(Some(err));
            }
        }
        cx.notify();
    }

    /// Resets a single customizable keyboard shortcut back to its OS default and re-binds GPUI.
    pub fn reset_shortcut(&mut self, action: KeyAction, cx: &mut Context<Self>) {
        self.settings.set_recording_action(None);
        self.settings.set_shortcut_warning(None);
        if self.config.keybindings.reset(action) {
            bind_keys(cx, &self.config.keybindings);
            self.persist_config();
            self.set_transient_notice(format!("Reset shortcut for {}", action.label()), cx);
        }
        cx.notify();
    }

    /// Resets all keyboard shortcuts back to OS defaults and re-binds GPUI.
    pub fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.settings.set_recording_action(None);
        self.settings.set_shortcut_warning(None);
        if self.config.keybindings.reset_all() {
            bind_keys(cx, &self.config.keybindings);
            self.persist_config();
            self.set_transient_notice("Reset all keyboard shortcuts to defaults", cx);
        }
        cx.notify();
    }

    /// Updates `sidebar_width` smoothly in memory during drag without writing `config.toml`.
    fn set_sidebar_width_live(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = AppConfig::clamp_sidebar_width(width);
        if (self.config.sidebar_width - clamped).abs() > 0.25 {
            self.config.sidebar_width = clamped;
            cx.notify();
        }
    }

    /// Persists `sidebar_width` once when a resize drag finishes.
    fn finish_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        self.persist_config();
        cx.notify();
    }

    /// Resets the sidebar width back to `DEFAULT_SIDEBAR_WIDTH` and persists once.
    fn reset_sidebar_width(&mut self, cx: &mut Context<Self>) {
        if (self.config.sidebar_width - DEFAULT_SIDEBAR_WIDTH).abs() > 0.25 {
            self.config.set_sidebar_width(DEFAULT_SIDEBAR_WIDTH);
            self.persist_config();
            self.set_transient_notice(
                format!("Sidebar width reset to {}px", DEFAULT_SIDEBAR_WIDTH as i32),
                cx,
            );
            cx.notify();
        }
    }

    /// Cycles the reading column width through `720 → 880 → 1080 → 1280 → 720`.
    fn cycle_content_width(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let next = next_content_width_preset(self.config.content_max_width);
        self.set_content_max_width(next, cx);
        self.set_transient_notice(format!("Reading width: {}px", next.round() as i32), cx);
        cx.notify();
    }

    fn toggle_font_popover(&mut self, cx: &mut Context<Self>) {
        self.dismiss_dropdowns_only();
        self.show_font_popover = !self.show_font_popover;
        cx.notify();
    }

    fn open_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.active_help_modal = None;
        self.settings
            .sync_editor_command(&self.config.editor_command);
        self.settings.set_active_tab(tab);
        self.show_settings = true;
        cx.notify();
    }

    /// Loads the built-in Welcome Guide showcase document and resets scroll/path state.
    pub fn open_welcome_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_builtin(WELCOME_MARKDOWN, window, cx);
    }

    fn show_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_builtin("", window, cx);
    }

    fn show_builtin(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_position(cx);
        self.focus_handle.focus(window, cx);
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = false;
        self._load_task = None;
        self.watch_task = None;
        self.dismiss_menus();
        self.active_help_modal = None;
        self.close_settings_quiet();
        self.status_notice = None;
        let loaded =
            LoadedDocument::parse(source, self.config.font_size, self.config.content_max_width);
        self.apply_loaded_document(loaded, None, None, window, cx);
        self.library_file_changed(cx);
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
        self.menu_opened_by_hover = None;
        self.show_font_popover = false;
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
            self.settings
                .sync_editor_command(&self.config.editor_command);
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
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    /// Handles `Escape` with strict precedence:
    /// 1. Settings text input / shortcut recording (handled earlier via `on_key_down`)
    /// 2. Context menu, top-bar menu dropdown, status-bar font popover, or Help modal
    /// 3. Settings modal
    /// 4. Document search
    /// 5. Active text selection
    /// 6. Error banner
    pub fn close_drawers(&mut self, cx: &mut Context<Self>) {
        let closed_font_popover = std::mem::take(&mut self.show_font_popover);
        self.menu_opened_by_hover = None;
        if self.context_menu.take().is_some()
            || self.open_menu.take().is_some()
            || closed_font_popover
            || self.active_help_modal.take().is_some()
        {
            cx.notify();
        } else if self.show_settings {
            self.close_settings(cx);
        } else if self.search.open {
            self.close_search(cx);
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
        self.preview_scrolled(cx);
        cx.notify();
    }

    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_to_end();
        self.preview_scrolled(cx);
        cx.notify();
    }

    fn scroll_by_px(&mut self, delta_px: f32, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.list_state.scroll_by(px(delta_px));
        self.preview_scrolled(cx);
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
        if self.modal()
            || self.workspace.busy
            || self.loading
            || self.show_settings
            || self.active_help_modal.is_some()
        {
            return;
        }
        if self.writing()
            && paths.paths().len() == 1
            && paths.paths()[0].extension().is_some_and(|ext| {
                ["png", "jpg", "jpeg", "gif", "webp"]
                    .iter()
                    .any(|s| ext.eq_ignore_ascii_case(s))
                    || (ext.eq_ignore_ascii_case("pdf") && self.over_source(window, cx))
            })
        {
            self.stage_attachment(None, Some(paths.paths()[0].clone()), window, cx);
            return;
        }
        if let Some(chosen) = pick_dropped_markdown_path(paths.paths()) {
            self.open_path(chosen, None, window, cx);
        }
    }

    fn build_settings_callbacks(&self, cx: &Context<Self>) -> SettingsCallbacks {
        let entity = cx.entity().downgrade();

        let e_close = entity.clone();
        let e_tab = entity.clone();
        let e_theme = entity.clone();
        let e_antialiasing = entity.clone();
        let e_width = entity.clone();
        let e_size = entity.clone();
        let e_zoom_in = entity.clone();
        let e_zoom_out = entity.clone();
        let e_reset_zoom = entity.clone();
        let e_body_font = entity.clone();
        let e_mono_font = entity.clone();
        let e_code_wrap = entity.clone();
        let e_source_line_numbers = entity.clone();
        let e_render_math = entity.clone();
        let e_render_mermaid = entity.clone();
        let e_restore_session = entity.clone();
        let e_show_all_files = entity.clone();
        let e_picker = entity.clone();
        let e_mono_all = entity.clone();
        let e_clear_search = entity.clone();
        let e_editor_cmd = entity.clone();
        let e_editor_focus = entity.clone();
        let e_editor_test = entity.clone();
        let e_record = entity.clone();
        let e_reset_shortcut = entity.clone();
        let e_reset_all = entity;

        SettingsCallbacks {
            on_close: Rc::new(move |_window, cx| {
                let _ = e_close.update(cx, |view, cx| view.close_settings(cx));
            }),
            on_select_tab: Rc::new(move |tab, _window, cx| {
                let _ = e_tab.update(cx, |view, cx| {
                    if view.settings.active_tab() == SettingsTab::General
                        && tab != SettingsTab::General
                    {
                        view.commit_pending_editor_input();
                    }
                    view.settings.set_active_tab(tab);
                    if tab == SettingsTab::General {
                        view.settings
                            .sync_editor_command(&view.config.editor_command);
                    }
                    cx.notify();
                });
            }),
            on_select_theme: Rc::new(move |mode, _window, cx| {
                let _ = e_theme.update(cx, |view, cx| view.set_theme_mode(mode, cx));
            }),
            on_set_text_antialiasing: Rc::new(move |mode, _window, cx| {
                let _ = e_antialiasing.update(cx, |view, cx| {
                    if view.config.text_antialiasing != mode {
                        view.config.text_antialiasing = mode;
                        TextRendering::apply(mode, cx);
                        view.persist_config();
                        // Repaint cached text too. Glyph metrics and Markdown layout are unchanged.
                        cx.refresh_windows();
                    }
                });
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
            on_toggle_source_line_numbers: Rc::new(move |enabled, _window, cx| {
                let _ = e_source_line_numbers.update(cx, |view, cx| {
                    if view.config.source_line_numbers != enabled {
                        view.config.source_line_numbers = enabled;
                        view.persist_config();
                        cx.notify();
                    }
                });
            }),
            on_toggle_render_math: Rc::new(move |enabled, _window, cx| {
                let _ = e_render_math.update(cx, |view, cx| view.set_render_math(enabled, cx));
            }),
            on_toggle_render_mermaid: Rc::new(move |enabled, _window, cx| {
                let _ =
                    e_render_mermaid.update(cx, |view, cx| view.set_render_mermaid(enabled, cx));
            }),
            on_toggle_restore_session: Rc::new(move |enabled, _window, cx| {
                let _ = e_restore_session.update(cx, |view, cx| {
                    view.set_restore_session(enabled, cx);
                });
            }),
            on_toggle_show_all_files: Rc::new(move |enabled, _window, cx| {
                let _ =
                    e_show_all_files.update(cx, |view, cx| view.set_show_all_files(enabled, cx));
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
            on_set_editor_command: Rc::new(move |cmd, _window, cx| {
                let _ = e_editor_cmd.update(cx, |view, cx| view.set_editor_command(cmd, cx));
            }),
            on_focus_editor_input: Rc::new(move |focused, _window, cx| {
                let _ = e_editor_focus.update(cx, |view, cx| {
                    view.settings.set_editor_focused(focused);
                    cx.notify();
                });
            }),
            on_test_editor_command: Rc::new(move |_window, cx| {
                let _ = e_editor_test.update(cx, |view, cx| view.test_editor_command(cx));
            }),
            on_start_record_shortcut: Rc::new(move |action, _window, cx| {
                let _ = e_record.update(cx, |view, cx| {
                    view.settings.set_recording_action(action);
                    cx.notify();
                });
            }),
            on_reset_shortcut: Rc::new(move |action, _window, cx| {
                let _ = e_reset_shortcut.update(cx, |view, cx| view.reset_shortcut(action, cx));
            }),
            on_reset_all_shortcuts: Rc::new(move |_window, cx| {
                let _ = e_reset_all.update(cx, |view, cx| view.reset_all_shortcuts(cx));
            }),
        }
    }

    fn render_titlebar(
        &self,
        window: &Window,
        reader: Option<&workspace::ReaderTitle<'_>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.theme.chrome;
        let left_pad = titlebar_controls_start(cfg!(target_os = "macos"));

        // Only standalone reading puts the file name here instead of in a tab.
        let parent_hint = self
            .current_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|dir| {
                reader.is_none() && (!self.show_sidebar || self.library_root() != Some(*dir))
            })
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        let wide = f32::from(window.viewport_size().width) > 760.;

        let file_active = self.open_menu == Some(TopMenu::File);
        let view_active = self.open_menu == Some(TopMenu::View);
        let options_active = self.open_menu == Some(TopMenu::Options);
        let help_active = self.open_menu == Some(TopMenu::Help);
        let has_file = self.current_path.is_some();
        let sidebar_icon = if self.show_sidebar {
            Icon::PanelLeftOpen
        } else {
            Icon::PanelLeft
        };
        let max_icon = if window.is_maximized() {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };

        let sidebar_fg = if self.show_sidebar {
            hsla_from_rgb(chrome.text)
        } else {
            hsla_from_rgb(chrome.text_muted)
        };
        let sidebar_icon_el = icon_svg(sidebar_icon, 16., sidebar_fg)
            .group_hover("titlebar-sidebar-toggle", move |s| {
                s.text_color(hsla_from_rgb(chrome.text))
            });

        let sidebar_btn = div()
            .id("titlebar-sidebar-toggle")
            .group("titlebar-sidebar-toggle")
            .w(px(SIDEBAR_TOGGLE_WIDTH))
            .h(px(24.))
            .flex_shrink_0()
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla_from_rgb(if self.show_sidebar {
                chrome.active_bg
            } else {
                chrome.titlebar_bg
            }))
            .child(sidebar_icon_el)
            .cursor_pointer()
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.dismiss_menus();
                this.show_sidebar = !this.show_sidebar;
                cx.notify();
            }));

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
            this.hover_top_menu(TopMenu::File, *hovered, cx);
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
            this.hover_top_menu(TopMenu::View, *hovered, cx);
        }));

        let options_btn = menu_bar_button(
            "menu-btn-options",
            "Options",
            Some(OPTIONS_MENU_WIDTH),
            options_active,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_top_menu(TopMenu::Options, cx);
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            this.hover_top_menu(TopMenu::Options, *hovered, cx);
        }));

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
            this.hover_top_menu(TopMenu::Help, *hovered, cx);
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
            .child(options_btn)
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
                    let closed_popover = std::mem::take(&mut this.show_font_popover);
                    this.menu_opened_by_hover = None;
                    if this.open_menu.take().is_some()
                        || this.context_menu.take().is_some()
                        || closed_popover
                    {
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
                    .child(reader.map_or_else(
                        || "mdview".to_string(),
                        |r| r.name.to_string_lossy().into_owned(),
                    )),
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

        let decorations = window.window_decorations();
        let inner_radii = inner_corner_radii(client_corner_radii(decorations));
        let show_window_controls =
            cfg!(target_os = "windows") || matches!(decorations, Decorations::Client { .. });

        let action =
            |id, icon, hint| folder::controls::button(self.theme, id, icon, hint).size(px(26.));
        let mut right_controls = div().flex_shrink_0().h_full().flex().items_center().child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .mr(px(8.))
                .when(reader.is_some() && !self.outline.is_empty(), |el| {
                    el.child(
                        action("reader-headings", Icon::List, "Jump to heading").on_click(
                            cx.listener(|this, _, window, cx| this.show_headings(window, cx)),
                        ),
                    )
                })
                .when(reader.is_some_and(|r| r.can_split), |el| {
                    el.child(
                        action("standalone-split", Icon::Split, "Open split view")
                            .when(wide, |el| {
                                el.w_auto()
                                    .gap(px(6.))
                                    .px(px(7.))
                                    .text_size(px(12.5))
                                    .child("Split")
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cycle_view(window, cx)),
                            ),
                    )
                })
                .when(
                    reader.is_none() && !self.show_sidebar && !self.home_visible(),
                    |el| {
                        el.child(
                            action("global-search", Icon::Search, "Find in Files").on_click(
                                cx.listener(|this, _, window, cx| this.search_library(window, cx)),
                            ),
                        )
                    },
                )
                .when(reader.is_none() && !self.home_visible(), |el| {
                    el.child(
                        action(
                            "global-shelf",
                            Icon::Shelf,
                            "Library shelf · pinned and recent",
                        )
                        .when(wide, |el| {
                            el.w_auto()
                                .gap(px(6.))
                                .px(px(7.))
                                .text_size(px(12.5))
                                .text_color(hsla_from_rgb(chrome.text))
                                .child("Shelf")
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.open_shelf(window, cx))),
                    )
                })
                .when(
                    has_file && self.has_text_canvas() && (wide || reader.is_some()),
                    |el| {
                        el.child(
                            action(
                                "titlebar-edit-btn",
                                Icon::ExternalLink,
                                "Edit on-disk file in external editor",
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.edit_current_file(cx))),
                        )
                    },
                ),
        );

        if show_window_controls {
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
                .child(
                    window_control_button(
                        "win-ctrl-close",
                        Icon::WindowClose,
                        WindowControlArea::Close,
                        chrome.text_muted,
                        chrome.close_hover_bg,
                        chrome.close_hover_fg,
                        cx.listener(|this, _, window, cx| this.request_exit(false, window, cx)),
                    )
                    .rounded_tr(inner_radii.top_right),
                );
        }

        div()
            .w_full()
            .h(px(TITLEBAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .rounded_tl(inner_radii.top_left)
            .rounded_tr(inner_radii.top_right)
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border))
            .child(left_controls)
            .child(drag_region)
            .child(right_controls)
            .into_any_element()
    }

    fn external_file_item(&self, id: &'static str, cx: &Context<Self>) -> AnyElement {
        // Never turn the text-editor shortcut into a system file launch.
        let text = self.has_text_canvas();
        menu_item(
            id,
            if text {
                "Edit in External Editor"
            } else {
                "Open with Default App"
            },
            text.then(|| self.config.keybindings.display(KeyAction::EditFile)),
            false,
            self.current_path.is_some(),
            self.theme,
            cx.listener(move |this, _, _, cx| {
                if text {
                    this.edit_current_file(cx);
                } else {
                    this.open_preview_externally(cx);
                }
            }),
        )
    }

    fn render_menu_dropdown(
        &self,
        menu: TopMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.theme.chrome;
        let kb = &self.config.keybindings;
        let viewport = window.viewport_size();
        let (inset_t, inset_r, inset_b, inset_l) =
            client_content_insets(window.window_decorations());
        let content_w = (f32::from(viewport.width) - inset_l - inset_r).max(0.);
        let content_h = (f32::from(viewport.height) - inset_t - inset_b).max(0.);
        let raw_anchor_x = menu_anchor_x(menu, cfg!(target_os = "macos"));
        let (anchor_x, _) = clamp_popup_position(
            (raw_anchor_x, TITLEBAR_HEIGHT + 1.),
            (MENU_DROPDOWN_WIDTH, 0.),
            (
                POPUP_VIEWPORT_MARGIN,
                TITLEBAR_HEIGHT + 1.,
                content_w,
                content_h,
            ),
            POPUP_VIEWPORT_MARGIN,
        );

        let mut panel = div()
            .id(("top-menu-dropdown", menu as usize))
            .max_h(px((content_h
                - TITLEBAR_HEIGHT
                - 2. * POPUP_VIEWPORT_MARGIN)
                .max(1.)))
            .overflow_y_scroll()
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
                        "file-shelf",
                        "Library Shelf…",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.open_shelf(window, cx)),
                    ))
                    .child(menu_item(
                        "file-new-note",
                        "New Note…",
                        Some(kb.display(KeyAction::NewNote)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.new_here(false, window, cx)),
                    ))
                    .child(menu_item(
                        "file-new-folder",
                        "New Folder…",
                        Some(kb.display(KeyAction::NewFolder)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.new_here(true, window, cx)),
                    ))
                    .child(menu_item(
                        "menu-file-open",
                        "Open File…",
                        Some(kb.display(KeyAction::OpenFile)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.prompt_open_file(window, cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-file-open-folder",
                        "Open Folder…",
                        None,
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.prompt_open_folder(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "file-save-note",
                        "Save",
                        Some(kb.display(KeyAction::SaveNote)),
                        false,
                        self.unsaved(),
                        self.theme,
                        cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                    ))
                    .child(menu_item(
                        "file-close-note",
                        if self.preview.is_some() {
                            "Close File"
                        } else {
                            "Close Note"
                        },
                        Some(kb.display(KeyAction::CloseNote)),
                        false,
                        !self.home_visible(),
                        self.theme,
                        cx.listener(|this, _, window, cx| this.close_current(window, cx)),
                    ))
                    .child(menu_item(
                        "file-recovery",
                        "Recovery…",
                        Some(kb.display(KeyAction::Recovery)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.show_recovery(window, cx)),
                    ))
                    .child(self.external_file_item("menu-file-edit", cx))
                    .child(menu_item(
                        "menu-file-reload",
                        "Reload",
                        Some(kb.display(KeyAction::ReloadFile)),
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
                        Some(kb.display(KeyAction::Quit)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| {
                            this.dismiss_menus();
                            this.request_exit(true, window, cx);
                        }),
                    ));
            }
            TopMenu::View => {
                let has_text = self.has_text_canvas() && !self.home_visible();
                panel = panel
                    .child(menu_item(
                        "menu-view-find",
                        "Find in Document…",
                        Some(kb.display(KeyAction::Find)),
                        false,
                        has_text,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.find_in_note(window, cx)),
                    ))
                    .child(menu_item(
                        "menu-view-find-in-files",
                        "Find in Files…",
                        Some(kb.display(KeyAction::SearchLibrary)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.search_library(window, cx)),
                    ))
                    .children(
                        [
                            (true, "menu-back", KeyAction::Back),
                            (false, "menu-forward", KeyAction::Forward),
                        ]
                        .map(|(back, id, action)| {
                            menu_item(
                                id,
                                if back { "Back" } else { "Forward" },
                                Some(kb.display(action)),
                                false,
                                self.workspace.can_travel(back),
                                self.theme,
                                cx.listener(move |this, _, window, cx| {
                                    this.dismiss_menus();
                                    this.travel(back, window, cx);
                                }),
                            )
                        }),
                    )
                    .child(menu_item(
                        "menu-headings",
                        "Jump to Heading…",
                        None,
                        false,
                        !self.outline.is_empty() || self.workspace.preview_stale,
                        self.theme,
                        cx.listener(|this, _, window, cx| this.show_headings(window, cx)),
                    ))
                    .child(menu_item(
                        "menu-backlinks",
                        "Backlinks",
                        None,
                        false,
                        self.preview.is_none()
                            && self.current_path.as_deref().is_some_and(|p| {
                                self.library_root().is_some_and(|r| p.starts_with(r))
                            }),
                        self.theme,
                        cx.listener(|this, _, window, cx| this.show_backlinks(window, cx)),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-view-sidebar",
                        "Sidebar",
                        Some(kb.display(KeyAction::ToggleOutline)),
                        self.show_sidebar,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_outline(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-code-wrap",
                        "Wrap Code Lines",
                        Some(kb.display(KeyAction::ToggleCodeWrap)),
                        self.config.code_wrap,
                        self.has_text_canvas(),
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_code_wrap(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-view-zoom-in",
                        "Zoom In",
                        Some(kb.display(KeyAction::ZoomIn)),
                        false,
                        self.has_text_canvas(),
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.zoom_in(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-zoom-out",
                        "Zoom Out",
                        Some(kb.display(KeyAction::ZoomOut)),
                        false,
                        self.has_text_canvas(),
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.zoom_out(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-reset-zoom",
                        "Reset Zoom",
                        Some(kb.display(KeyAction::ResetZoom)),
                        false,
                        self.has_text_canvas(),
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.reset_zoom(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-view-top",
                        "Scroll to Top",
                        Some(kb.display(KeyAction::ScrollToTop)),
                        false,
                        has_text,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.scroll_to_top(cx);
                        }),
                    ));
            }
            TopMenu::Options => {
                let theme_switch_label = match self.theme.mode {
                    ThemeMode::Dark => "Switch to Light Theme",
                    ThemeMode::Light => "Switch to Dark Theme",
                };
                panel = panel
                    .child(menu_item(
                        "menu-options-theme",
                        theme_switch_label,
                        Some(kb.display(KeyAction::ToggleTheme)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_theme(cx);
                        }),
                    ))
                    .child(menu_item(
                        "menu-options-show-all-files",
                        "Show All Files in Sidebar",
                        None,
                        self.config.show_all_files,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_show_all_files(cx);
                        }),
                    ))
                    .child(menu_separator(self.theme))
                    .child(menu_item(
                        "menu-options-settings",
                        "Settings…",
                        Some(kb.display(KeyAction::ToggleSettings)),
                        false,
                        true,
                        self.theme,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_settings(cx);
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

        // Transparent backdrop starts below the 36px titlebar so hovering between `File`, `Options`,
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
                            this.menu_opened_by_hover = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.open_menu = None;
                            this.menu_opened_by_hover = None;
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
        let kb = &self.config.keybindings;
        let viewport = window.viewport_size();
        let (inset_t, inset_r, inset_b, inset_l) =
            client_content_insets(window.window_decorations());
        let content_w = (f32::from(viewport.width) - inset_l - inset_r).max(0.);
        let content_h = (f32::from(viewport.height) - inset_t - inset_b).max(0.);
        let (x, y) = clamp_popup_position(
            (f32::from(pos.x) - inset_l, f32::from(pos.y) - inset_t),
            (CONTEXT_MENU_WIDTH, CONTEXT_MENU_HEIGHT),
            (
                POPUP_VIEWPORT_MARGIN,
                TITLEBAR_HEIGHT + 4.,
                content_w,
                content_h - STATUS_BAR_HEIGHT,
            ),
            POPUP_VIEWPORT_MARGIN,
        );

        let has_selection = self.text_selection.has_selection();
        let has_file = self.current_path.is_some();
        let theme_switch_label = match self.theme.mode {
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
                Some(kb.display(KeyAction::OpenFile)),
                false,
                true,
                self.theme,
                cx.listener(|this, _, window, cx| {
                    this.prompt_open_file(window, cx);
                }),
            ))
            .child(self.external_file_item("ctx-edit-file", cx))
            .child(menu_item(
                "ctx-reload",
                "Reload",
                Some(kb.display(KeyAction::ReloadFile)),
                false,
                has_file,
                self.theme,
                cx.listener(|this, _, window, cx| {
                    this.reload_current_file(window, cx);
                }),
            ))
            .child(menu_separator(self.theme))
            .child(menu_item(
                "ctx-sidebar",
                "Sidebar",
                Some(kb.display(KeyAction::ToggleOutline)),
                self.show_sidebar,
                true,
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_outline(cx);
                }),
            ))
            .child(menu_item(
                "ctx-code-wrap",
                "Wrap Code Lines",
                Some(kb.display(KeyAction::ToggleCodeWrap)),
                self.config.code_wrap,
                self.has_text_canvas(),
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.toggle_code_wrap(cx);
                }),
            ))
            .child(menu_item(
                "ctx-theme",
                theme_switch_label,
                Some(kb.display(KeyAction::ToggleTheme)),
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
                Some(kb.display(KeyAction::ScrollToTop)),
                false,
                self.has_text_canvas(),
                self.theme,
                cx.listener(|this, _, _, cx| {
                    this.scroll_to_top(cx);
                }),
            ))
            .child(menu_item(
                "ctx-settings",
                "Settings…",
                Some(kb.display(KeyAction::ToggleSettings)),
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
        let scroll_pos =
            (-f32::from(self.list_state.scroll_px_offset_for_scrollbar().y)).clamp(0.0, max_offset);
        let pct = ((scroll_pos / max_offset) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        Some(pct)
    }

    fn render_outline_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let count = self.outline.len();
        let outline = Arc::clone(&self.outline);
        let active_ix = self.active_outline_index();
        let app_weak = cx.entity().downgrade();

        uniform_list("doc-outline-list", count, move |range, _window, _cx| {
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
                        .h(px(28.))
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
                        .on_click(move |_, window, cx| {
                            let _ = app_for_click.update(cx, |view, cx| {
                                if view.modal() {
                                    view.dismiss_dialog(window, cx);
                                }
                                view.jump_to_block(block_ix, cx);
                            });
                        })
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(if is_top { 13. } else { 12.5 }))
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
        })
        .size_full()
        .p(px(6.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 4.))
        .track_scroll(&self.outline_scroll)
        .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let (list, scroll) = self.render_folder_list(cx);
        let sidebar_width = AppConfig::clamp_sidebar_width(self.config.sidebar_width);
        let resize_handle = SidebarResizeHandle::new(
            "sidebar-resize-handle",
            cx.entity().downgrade(),
            sidebar_width,
            hsla_from_rgb(chrome.border),
            hsla_from_rgb(chrome.accent),
        );

        div()
            .flex_shrink_0()
            .h_full()
            .flex()
            .child(
                div()
                    .w(px(sidebar_width))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(hsla_from_rgb(chrome.titlebar_bg))
                    .children(self.render_loose_notes(cx))
                    .when_some(self.folder.as_ref(), |el, folder| {
                        el.child(self.render_folder_toolbar(folder, cx))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(list)
                            .when_some(scroll, |el, scroll| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .right_0()
                                        .bottom_0()
                                        .w(px(SCROLLBAR_TRACK_SIZE))
                                        .child(VerticalScrollbar::new(
                                            "sidebar-vertical-scrollbar",
                                            scroll.0.borrow().base_handle.clone(),
                                            ScrollbarPalette::from_chrome(&chrome),
                                        )),
                                )
                            }),
                    ),
            )
            .child(resize_handle)
            .into_any_element()
    }

    fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let inner_radii = inner_corner_radii(client_corner_radii(window.window_decorations()));
        let home = self.home_visible();
        let editing = self.writing();
        let width = f32::from(window.viewport_size().width);
        let (stats_text, progress_text) = if home {
            (String::new(), None)
        } else if let Some(preview) = &self.preview {
            match preview {
                Preview::Text(language) => (
                    format!(
                        "Read-only · {language} · {} lines",
                        self.document.stats.line_count
                    ),
                    self.scroll_progress_percent().map(|pct| format!("{pct}%")),
                ),
                Preview::Image(image) => (
                    format!("Read-only · {} × {} px", image.width, image.height),
                    None,
                ),
                Preview::Unsupported(_) => ("Preview unavailable".into(), None),
            }
        } else if let Some((lines, bytes)) = self.source_stats(cx) {
            (format!("{lines} lines · {}", format_byte_size(bytes)), None)
        } else {
            let stats = &self.document.stats;
            let size_label = format_byte_size(stats.byte_len);
            (
                format!(
                    "{} words · {} lines · {}",
                    stats.word_count, stats.line_count, size_label
                ),
                self.scroll_progress_percent().map(|pct| format!("{pct}%")),
            )
        };
        let theme_name = match self.config.theme_mode {
            ThemePreference::Fixed(ThemeMode::Dark) => "GitHub Dark",
            ThemePreference::Fixed(ThemeMode::Light) => "GitHub Light",
            ThemePreference::System => match self.theme.mode {
                ThemeMode::Dark => "System Dark",
                ThemeMode::Light => "System Light",
            },
        };
        let wrap_label = if self.config.code_wrap {
            "Wrap"
        } else {
            "Scroll"
        };
        let width_text = format!("{}px", self.config.content_max_width.round() as i32);
        let zoom_text = format!("{}px", self.config.font_size.round() as i32);

        let wrap_btn = status_bar_button(
            "status-code-wrap-btn",
            wrap_label,
            self.config.code_wrap,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_code_wrap(cx);
            }),
        );

        let width_btn = status_bar_button(
            "status-width-btn",
            width_text,
            false,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.cycle_content_width(cx);
            }),
        );

        let font_btn = status_bar_button(
            "status-font-size-btn",
            zoom_text,
            self.show_font_popover,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_font_popover(cx);
            }),
        );

        let theme_btn = status_bar_button(
            "status-theme-btn",
            theme_name,
            false,
            self.theme,
            cx.listener(|this, _, _, cx| {
                this.toggle_theme(cx);
            }),
        );

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .rounded_bl(inner_radii.bottom_left)
            .rounded_br(inner_radii.bottom_right)
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .border_t_1()
            .border_color(hsla_from_rgb(chrome.border))
            .text_size(px(12.))
            .text_color(hsla_from_rgb(chrome.text_muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w_0()
                    .flex_1()
                    .when(editing, |el| el.child(self.editing_tools(cx)))
                    .when_else(
                        self.status_notice.is_some(),
                        |el| {
                            let notice = self.status_notice.clone().unwrap_or_default();
                            el.child(
                                div()
                                    .id("status-message")
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(folder::controls::tip(self.theme, notice.clone()))
                                    .text_color(hsla_from_rgb(chrome.accent))
                                    .child(notice),
                            )
                        },
                        |el| el.child(div().min_w_0().truncate().child(stats_text)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(!editing && width >= 640., |el| {
                        el.when_some(progress_text, |el, pct| {
                            el.child(div().px(px(5.)).child(pct))
                        })
                    })
                    .when(
                        !home && !editing && self.has_text_canvas() && width >= 600.,
                        |el| {
                            el.child(
                                wrap_btn.tooltip(folder::controls::tip(
                                    self.theme,
                                    "Toggle code wrapping",
                                )),
                            )
                            .child(
                                width_btn.tooltip(folder::controls::tip(
                                    self.theme,
                                    "Reading column width",
                                )),
                            )
                        },
                    )
                    .when(!home && self.has_text_canvas(), |el| {
                        el.child(font_btn.tooltip(folder::controls::tip(self.theme, "Font size")))
                    })
                    .child(theme_btn),
            )
            .into_any_element()
    }

    fn render_font_popover(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let can_zoom_out = self.config.font_size > MIN_FONT_SIZE + 0.01;
        let can_zoom_in = self.config.font_size < MAX_FONT_SIZE - 0.01;
        let is_default = (self.config.font_size - DEFAULT_FONT_SIZE).abs() < 0.01;
        let size_label = format!("{}px", self.config.font_size.round() as i32);

        type PopoverClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;
        let popover_btn = |id: &'static str,
                           label: &'static str,
                           enabled: bool,
                           accent: bool,
                           on_click: PopoverClickHandler| {
            let mut el = div()
                .id(id)
                .h(px(24.))
                .px(px(8.))
                .rounded(px(4.))
                .border_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .bg(hsla_from_rgb(chrome.panel_bg))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .font_weight(if accent {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(hsla_from_rgb(if !enabled {
                    chrome.text_muted
                } else if accent {
                    chrome.accent
                } else {
                    chrome.text
                }));
            if enabled {
                el = el
                    .cursor_pointer()
                    .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .on_click(move |ev, window, cx| on_click(ev, window, cx));
            }
            el.child(label)
        };

        let panel = div()
            .id("status-font-popover")
            .absolute()
            .bottom(px(STATUS_BAR_HEIGHT + 6.))
            .right(px(88.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(hsla_from_rgb(chrome.menu_bg))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .shadow(popup_shadows())
            .flex()
            .items_center()
            .gap(px(5.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(popover_btn(
                "popover-font-dec",
                "−",
                can_zoom_out,
                false,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.zoom_out(cx);
                })),
            ))
            .child(
                div()
                    .min_w(px(38.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla_from_rgb(chrome.text))
                    .child(size_label),
            )
            .child(popover_btn(
                "popover-font-inc",
                "+",
                can_zoom_in,
                false,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.zoom_in(cx);
                })),
            ))
            .child(popover_btn(
                "popover-font-reset",
                "Reset",
                !is_default,
                false,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.reset_zoom(cx);
                })),
            ))
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .mx(px(2.))
                    .bg(hsla_from_rgb(chrome.border_subtle)),
            )
            .child(popover_btn(
                "popover-open-fonts",
                "Fonts…",
                true,
                true,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.open_settings_tab(SettingsTab::Typography, cx);
                })),
            ));

        div()
            .id("status-font-popover-overlay")
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("status-font-popover-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.show_font_popover {
                                this.show_font_popover = false;
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            if this.show_font_popover {
                                this.show_font_popover = false;
                                cx.notify();
                            }
                        }),
                    ),
            )
            .child(panel)
            .into_any_element()
    }

    fn render_document_canvas(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.preview_pending.is_some() {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .bg(hsla_from_rgb(self.theme.markdown.canvas_bg))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(hsla_from_rgb(self.theme.markdown.text_muted))
                .child("Updating preview…")
                .into_any_element();
        }
        let chrome = self.theme.chrome;
        let md = self.theme.markdown;
        let doc = Arc::clone(&self.document);
        let app_weak = cx.entity().downgrade();
        let selection = self
            .text_selection
            .for_preview(&doc, self.focus_handle.clone());
        if selection.dragging_preview() && !self.modal() {
            let map = selection.clone();
            let view = app_weak.clone();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Some(delta) = map.edge_scroll(window, &view.list_state) {
                        view.list_state.scroll_by(delta);
                        view.preview_scrolled(cx);
                        cx.notify();
                    }
                });
            });
        }
        let app_for_sel = app_weak.clone();
        let on_selection_change: SelectionChangeHandler = Rc::new(move |_window, cx| {
            let _ = app_for_sel.update(cx, |_view, cx| {
                cx.notify();
            });
        });

        let render_ctx = RenderContext {
            literal: matches!(self.preview, Some(Preview::Text(_))),
            theme: self.theme,
            body_font: self.settings.effective_body_font(&self.config),
            mono_font: self.settings.effective_mono_font(&self.config),
            font_size: self.config.font_size,
            content_max_width: self.config.content_max_width,
            code_wrap: self.config.code_wrap,
            render_math: self.config.render_math,
            render_mermaid: self.config.render_mermaid,
            base_dir: self
                .current_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
            copied_code_group: self.copied_code_group,
            copied_rich_block: self.copied_rich_block,
            total_blocks: doc.blocks.len(),
            highlight_cache: Rc::clone(&self.highlight_cache),
            inline_cache: Rc::clone(&self.inline_cache),
            text_selection: selection,
            search: self.search.highlights(self.theme.mode, app_weak.clone()),
            pending_images: self.preview_images(),
            on_selection_change,
            code_scroll_handles: Rc::clone(&self.code_scroll_handles),
            code_wrap_overrides: Rc::clone(&self.code_wrap_overrides),
            rich_render_cache: Rc::clone(&self.rich_render_cache),
            rich_source_overrides: Rc::clone(&self.rich_source_overrides),
            image_path_cache: Rc::clone(&self.image_path_cache),
            on_action: Rc::new(move |action, cx| {
                use crate::render::RenderAction as A;
                let _ = app_weak.update(cx, |view, cx| match action {
                    A::OpenLink(url, window) => view.handle_link(url, window, cx),
                    A::ToggleCodeWrap(id) => view.toggle_block_code_wrap(id, cx),
                    A::CodeCopied(id) => view.mark_code_copied(id, cx),
                    A::ToggleRichSource(ix) => view.toggle_rich_source_view(ix, cx),
                    A::RichCopied(ix) => view.mark_rich_copied(ix, cx),
                    A::RequestRichRender(ix, key, src) => {
                        view.request_rich_render(ix, key, src, cx)
                    }
                    A::RequestInlineMath(ix, key, src, size) => {
                        view.request_rich_render_sized(ix, key, src, size, cx)
                    }
                });
            }),
        };

        let viewport: AnyElement = if let Some(Preview::Image(image)) = &self.preview {
            preview::image_view(image.image.clone())
        } else if let Some(Preview::Unsupported(reason)) = &self.preview {
            let file_name = self
                .current_path
                .as_deref()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(px(24.))
                .child(
                    div()
                        .max_w(px(380.))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .w(px(56.))
                                .h(px(56.))
                                .rounded(px(12.))
                                .bg(hsla_from_rgb(chrome.panel_bg))
                                .border_1()
                                .border_color(hsla_from_rgb(chrome.border_subtle))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon_svg(Icon::File, 26., hsla_from_rgb(chrome.text_muted))),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .max_w_full()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(hsla_from_rgb(chrome.text))
                                        .child(file_name),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(hsla_from_rgb(chrome.text_muted))
                                        .child(*reason),
                                ),
                        )
                        .child(
                            div()
                                .id("open-unsupported-externally")
                                .mt(px(4.))
                                .px(px(14.))
                                .py(px(7.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .bg(hsla_from_rgb(chrome.accent))
                                .text_color(hsla_from_rgb(Rgb::new(0xFFFFFF)))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_preview_externally(cx);
                                }))
                                .child(icon_svg(
                                    Icon::ExternalLink,
                                    14.,
                                    hsla_from_rgb(Rgb::new(0xFFFFFF)),
                                ))
                                .child("Open with Default App"),
                        ),
                )
                .into_any_element()
        } else if doc.blocks.is_empty() && !self.loading {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .text_color(hsla_from_rgb(md.text_muted))
                .child(if self.preview.is_some() {
                    "Empty text file"
                } else {
                    "Empty Markdown document"
                })
                .into_any_element()
        } else {
            let list_el = list(self.list_state.clone(), move |ix, _window, cx| {
                match doc.blocks.get(ix) {
                    Some(block) => render_block(ix, block, &render_ctx, cx),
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
                            {
                                let view = cx.weak_entity();
                                move |cx| {
                                    let _ = view.update(cx, |view, cx| view.preview_scrolled(cx));
                                }
                            },
                        )),
                )
                .into_any_element()
        };

        div()
            .id("doc-canvas")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(hsla_from_rgb(md.canvas_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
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
            .when(self.search.open && self.has_text_canvas(), |el| {
                el.child(self.render_search(cx))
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
        let key_ctx = if self.modal() || self.workspace.busy {
            "NoteDialog"
        } else if self.show_settings {
            match self.settings.keyboard_mode() {
                SettingsKeyboardMode::None => "MdView",
                SettingsKeyboardMode::FontSearch => "SettingsSearch",
                SettingsKeyboardMode::EditorInput => "SettingsInput",
                SettingsKeyboardMode::RecordingShortcut => "SettingsRecord",
            }
        } else if self.source_focused(window, cx) || self.library_input_focused(window, cx) {
            "Writing"
        } else if self.editing_search() {
            "DocumentFind"
        } else {
            "MdView"
        };

        let ui_font = self.settings.effective_body_font(&self.config);
        let inner_radii = inner_corner_radii(client_corner_radii(window.window_decorations()));

        let reader = if self.show_sidebar || self.folder.is_some() {
            None
        } else {
            self.workspace.reader_title(self.current_path.as_deref())
        };
        let root = with_corner_radii(
            div()
                .id("mdview-root")
                .relative()
                .key_context(key_ctx)
                .track_focus(&self.focus_handle)
                .size_full()
                .flex()
                .flex_col()
                .font_family(ui_font)
                .bg(hsla_from_rgb(chrome.window_bg))
                .text_color(hsla_from_rgb(chrome.text)),
            inner_radii,
        )
        .on_drop(cx.listener(Self::handle_drop))
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if this.modal() {
                if event.keystroke.key == "escape" {
                    this.dismiss_dialog(window, cx);
                } else {
                    this.switcher_key(&event.keystroke.key, window, cx);
                }
                return;
            }
            if this.workspace.busy
                || this.library_input_focused(window, cx)
                || this.source_focused(window, cx)
            {
                return;
            }
            if this.editing_search() {
                this.search_key_down(event, cx);
                return;
            }
            // The root initially owns focus. A handler on the home page or
            // toolbar itself would never see the first Tab from the reader.
            let mods = event.keystroke.modifiers;
            if event.keystroke.key == "tab"
                && !mods.control
                && !mods.platform
                && !mods.alt
                && !this.show_settings
                && this.active_help_modal.is_none()
                && this.open_menu.is_none()
                && this.context_menu.is_none()
            {
                if mods.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
                return;
            }
            if !this.show_settings || !this.settings.captures_keyboard() {
                return;
            }
            let wants_paste = this.settings.keyboard_mode() == SettingsKeyboardMode::EditorInput
                && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                && !event.keystroke.modifiers.alt
                && event.keystroke.key.eq_ignore_ascii_case("v");
            let clipboard = if wants_paste {
                cx.read_from_clipboard().and_then(|item| item.text())
            } else {
                None
            };
            match this
                .settings
                .handle_key_down_with_clipboard(event, clipboard.as_deref())
            {
                SettingsKeyOutcome::Ignored => {}
                SettingsKeyOutcome::Consumed => {
                    cx.stop_propagation();
                    cx.notify();
                }
                SettingsKeyOutcome::CommitEditorCommand(cmd) => {
                    cx.stop_propagation();
                    this.set_editor_command(cmd, cx);
                }
                SettingsKeyOutcome::AssignShortcut { action, keystroke } => {
                    cx.stop_propagation();
                    this.assign_shortcut(action, &keystroke, cx);
                }
                SettingsKeyOutcome::ResetShortcut(action) => {
                    cx.stop_propagation();
                    this.reset_shortcut(action, cx);
                }
            }
        }))
        .on_action(cx.listener(|this, _: &NewNote, window, cx| this.new_here(false, window, cx)))
        .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.new_here(true, window, cx)))
        .on_action(cx.listener(|this, _: &SaveNote, window, cx| this.save_note(window, cx)))
        .on_action(cx.listener(|this, _: &CloseNote, window, cx| this.close_current(window, cx)))
        .on_action(
            cx.listener(|this, _: &SearchLibrary, window, cx| this.search_library(window, cx)),
        )
        .on_action(cx.listener(|this, _: &Back, window, cx| this.travel(true, window, cx)))
        .on_action(cx.listener(|this, _: &Forward, window, cx| this.travel(false, window, cx)))
        .on_action(cx.listener(|this, _: &CycleView, window, cx| this.cycle_view(window, cx)))
        .on_action(cx.listener(|this, _: &Recovery, window, cx| this.show_recovery(window, cx)))
        .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_exit(true, window, cx)))
        .on_action(cx.listener(|this, _: &Find, window, cx| this.find_in_note(window, cx)))
        .on_action(cx.listener(|this, _: &OpenFile, window, cx| {
            this.prompt_open_file(window, cx);
        }))
        .on_action(cx.listener(|this, _: &EditFile, _, cx| {
            this.edit_current_file(cx);
        }))
        .on_action(cx.listener(|this, _: &ReloadFile, window, cx| {
            this.reload_current_file(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CopySelection, _, cx| {
            this.copy_selection(cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleCodeWrap, _, cx| {
            if this.has_text_canvas() {
                this.toggle_code_wrap(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
            this.toggle_theme(cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleSettings, window, cx| {
            this.focus_handle.focus(window, cx);
            this.toggle_settings(cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleOutline, _, cx| {
            this.toggle_outline(cx);
        }))
        .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
            if this.has_text_canvas() {
                this.zoom_in(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
            if this.has_text_canvas() {
                this.zoom_out(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ResetZoom, _, cx| {
            if this.has_text_canvas() {
                this.reset_zoom(cx);
            }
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
        .child(self.render_titlebar(window, reader.as_ref(), cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .when(self.show_sidebar, |el| el.child(self.render_sidebar(cx)))
                .child(self.render_workspace(window, reader.is_some(), cx)),
        )
        .child(self.render_status_bar(window, cx))
        .when_some(self.open_menu, |el, menu| {
            el.child(self.render_menu_dropdown(menu, window, cx))
        })
        .when_some(self.context_menu, |el, pos| {
            el.child(self.render_context_menu(pos, window, cx))
        })
        .when(self.show_font_popover, |el| {
            el.child(self.render_font_popover(cx))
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
                    el.child(render_about_modal(
                        self.theme,
                        self.config.text_antialiasing,
                        on_close,
                        on_open_url,
                    ))
                }
                HelpModal::Shortcuts => el.child(render_shortcuts_modal(
                    self.theme,
                    &self.config.keybindings,
                    on_close,
                )),
            }
        })
        .when(self.show_settings, |el| {
            let callbacks = self.build_settings_callbacks(cx);
            el.child(render_settings_modal(
                &self.settings,
                &self.config,
                self.theme,
                self.system_mode,
                callbacks,
            ))
        })
        .when(self.modal(), |el| el.child(self.render_dialog(window, cx)))
        .when(self.workspace.busy, |el| {
            el.child(div().id("file-operation").absolute().inset_0().occlude())
        });

        client_side_decorations(root, hsla_from_rgb(chrome.border), window)
    }
}

#[derive(Default)]
struct SidebarDragInner {
    dragging: bool,
    hovered: bool,
    start_x: f32,
    start_width: f32,
}

#[derive(Clone, Default)]
struct SidebarDragState {
    inner: Rc<RefCell<SidebarDragInner>>,
}

fn sidebar_drag_bounds(rule: Bounds<Pixels>) -> Bounds<Pixels> {
    let extra = px(SIDEBAR_RESIZE_HANDLE_WIDTH) - rule.size.width;
    Bounds::new(
        point(rule.origin.x - extra / 2., rule.origin.y),
        size(px(SIDEBAR_RESIZE_HANDLE_WIDTH), rule.size.height),
    )
}

/// A one-pixel rule with a wider mouse target along the sidebar's right edge.
///
/// Uses GPUI window-level mouse listeners (matching `scrollbar.rs`) so fast drags stay smooth
/// outside the 5px strip, double-click resets width to `230px`, and `config.toml` is persisted
/// once on mouse-up with zero idle overhead.
struct SidebarResizeHandle {
    id: ElementId,
    app: WeakEntity<MdViewApp>,
    current_width: f32,
    border_color: Hsla,
    accent_color: Hsla,
}

impl SidebarResizeHandle {
    fn new(
        id: impl Into<ElementId>,
        app: WeakEntity<MdViewApp>,
        current_width: f32,
        border_color: Hsla,
        accent_color: Hsla,
    ) -> Self {
        Self {
            id: id.into(),
            app,
            current_width,
            border_color,
            accent_color,
        }
    }
}

impl Element for SidebarResizeHandle {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style {
            flex_shrink: 0.0,
            ..Style::default()
        };
        style.size.width = Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(
            SIDEBAR_DIVIDER_WIDTH,
        ))));
        style.size.height = Length::Definite(DefiniteLength::Fraction(1.0));
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        window.insert_hitbox(sidebar_drag_bounds(bounds), HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let state = if let Some(global_id) = global_id {
            window.with_element_state::<SidebarDragState, _>(global_id, |prev, _| {
                let s = prev.unwrap_or_default();
                (s.clone(), s)
            })
        } else {
            SidebarDragState::default()
        };

        let is_hovered = hitbox.is_hovered(window);
        let is_dragging = {
            let mut inner = state.inner.borrow_mut();
            inner.hovered = is_hovered;
            inner.dragging
        };

        window.set_cursor_style(CursorStyle::ResizeLeftRight, hitbox);

        let line_w = if is_dragging || is_hovered {
            2.
        } else {
            SIDEBAR_DIVIDER_WIDTH
        };
        let line_color = if is_dragging {
            self.accent_color
        } else if is_hovered {
            self.accent_color.opacity(0.75)
        } else {
            self.border_color
        };
        let line_bounds = Bounds::new(
            point(bounds.right() - px(line_w), bounds.origin.y),
            size(px(line_w), bounds.size.height),
        );
        window.paint_quad(fill(line_bounds, line_color));

        // MouseDown: double-click resets width; single-click starts smooth resize drag.
        {
            let hitbox = hitbox.clone();
            let state = state.clone();
            let app = self.app.clone();
            let start_width = self.current_width;
            window.on_mouse_event(
                move |ev: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble
                        || ev.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    if ev.click_count >= 2 {
                        state.inner.borrow_mut().dragging = false;
                        let _ = app.update(cx, |view, cx| view.reset_sidebar_width(cx));
                        cx.stop_propagation();
                        window.refresh();
                        return;
                    }
                    let mut inner = state.inner.borrow_mut();
                    inner.dragging = true;
                    inner.start_x = f32::from(ev.position.x);
                    inner.start_width = start_width;
                    drop(inner);
                    cx.stop_propagation();
                    window.refresh();
                },
            );
        }

        // MouseMove: live in-memory width update during drag, or repaint on hover edge.
        {
            let hitbox = hitbox.clone();
            let state = state.clone();
            let app = self.app.clone();
            window.on_mouse_event(
                move |ev: &MouseMoveEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let (dragging, start_x, start_width, prev_hovered) = {
                        let inner = state.inner.borrow();
                        (
                            inner.dragging,
                            inner.start_x,
                            inner.start_width,
                            inner.hovered,
                        )
                    };
                    if dragging {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            let delta = f32::from(ev.position.x) - start_x;
                            let _ = app.update(cx, |view, cx| {
                                view.set_sidebar_width_live(start_width + delta, cx);
                            });
                        } else {
                            state.inner.borrow_mut().dragging = false;
                            let _ = app.update(cx, |view, cx| view.finish_sidebar_resize(cx));
                            window.refresh();
                        }
                        return;
                    }
                    let now_hovered = hitbox.is_hovered(window);
                    if now_hovered != prev_hovered {
                        state.inner.borrow_mut().hovered = now_hovered;
                        window.refresh();
                    }
                },
            );
        }

        // MouseUp: end drag and persist config.toml ONCE.
        {
            let state = state.clone();
            let app = self.app.clone();
            window.on_mouse_event(
                move |ev: &MouseUpEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                        return;
                    }
                    let was_dragging = {
                        let mut inner = state.inner.borrow_mut();
                        let prev = inner.dragging;
                        inner.dragging = false;
                        prev
                    };
                    if was_dragging {
                        let _ = app.update(cx, |view, cx| view.finish_sidebar_resize(cx));
                        window.refresh();
                    }
                },
            );
        }
    }
}

fn status_bar_button(
    id: &'static str,
    label: impl Into<SharedString>,
    active: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let chrome = theme.chrome;
    div()
        .id(id)
        .h(px(22.))
        .px(px(6.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(if active {
            hsla_from_rgb(chrome.active_bg)
        } else {
            rgba(0x0000_0000).into()
        })
        .text_color(hsla_from_rgb(if active {
            chrome.accent
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            s.bg(hsla_from_rgb(chrome.hover_bg))
                .text_color(hsla_from_rgb(chrome.text))
        })
        .on_click(on_click)
        .child(label.into())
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
        .flex_none()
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
                        .h(px(14.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |el| {
                            el.child(icon_svg(Icon::Check, 11., hsla_from_rgb(chrome.accent)))
                        }),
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
        .flex_none()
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
            if !id.is_empty() {
                anchors.entry(id.to_string()).or_insert(block_ix);
            }
            entries.push(OutlineEntry {
                block_ix,
                level: *level,
                title,
            });
        }
    }

    (entries, anchors)
}

/// Classify a link without probing the filesystem or launching file handlers.
pub fn classify_link(raw_url: &str, base_dir: Option<&Path>) -> LinkTarget {
    let url = raw_url.trim();
    if url.is_empty() {
        return LinkTarget::Ignored;
    }

    if let Some(anchor) = url.strip_prefix('#') {
        return LinkTarget::Anchor(
            percent_encoding::percent_decode_str(anchor)
                .decode_utf8_lossy()
                .into_owned(),
        );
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
    let Ok(decoded) = percent_encoding::percent_decode_str(clean_path).decode_utf8() else {
        return LinkTarget::Ignored;
    };
    let candidate = Path::new(decoded.as_ref());
    if folder::is_markdown(candidate) {
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else if let Some(dir) = base_dir {
            dir.join(candidate)
        } else {
            candidate.to_path_buf()
        };
        return LinkTarget::LocalFile {
            path: resolved,
            anchor: anchor_part.map(|s| {
                percent_encoding::percent_decode_str(&s)
                    .decode_utf8_lossy()
                    .into_owned()
            }),
        };
    }

    // Non-note links are for explicit clicks on relative local attachments,
    // never a URL, device or UNC path. Do not dispatch to the OS handler.
    if let Some(dir) = base_dir {
        if !decoded.contains([':', '\\', '\0'])
            && !decoded.starts_with('/')
            && !decoded.ends_with('/')
            && candidate.file_name().is_some()
        {
            return LinkTarget::LocalFile {
                path: dir.join(candidate),
                anchor: None,
            };
        }
    }
    LinkTarget::Ignored
}

/// Picks the best Markdown file from a list of dropped external paths.
pub fn pick_dropped_markdown_path(paths: &[PathBuf]) -> Option<PathBuf> {
    if let Some(md) = paths.iter().find(|p| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdx" | "mkd" | "mdown" | "txt"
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
    fn window_appearance_includes_vibrant_variants() {
        assert_eq!(appearance_mode(WindowAppearance::Light), ThemeMode::Light);
        assert_eq!(
            appearance_mode(WindowAppearance::VibrantLight),
            ThemeMode::Light
        );
        assert_eq!(appearance_mode(WindowAppearance::Dark), ThemeMode::Dark);
        assert_eq!(
            appearance_mode(WindowAppearance::VibrantDark),
            ThemeMode::Dark
        );
    }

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
            LinkTarget::LocalFile {
                path: PathBuf::from("/workspace/docs/../README.md"),
                anchor: Some("install".into()),
            }
        );
        for name in ["diagram.png", "source.c", "readme.txt"] {
            assert_eq!(
                classify_link(&format!("my%20files/{name}"), Some(base)),
                LinkTarget::LocalFile {
                    path: base.join("my files").join(name),
                    anchor: None
                }
            );
        }
        for blocked in [
            "//host/a.png",
            "file:///a.txt",
            "%5C%5Chost/a.c",
            "data:text/plain,x",
            "/etc/passwd",
        ] {
            assert_eq!(classify_link(blocked, Some(base)), LinkTarget::Ignored);
        }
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
    fn menu_anchor_x_aligns_file_view_options_and_help() {
        let file = menu_anchor_x(TopMenu::File, false);
        let view = menu_anchor_x(TopMenu::View, false);
        let options = menu_anchor_x(TopMenu::Options, false);
        let help = menu_anchor_x(TopMenu::Help, false);
        assert_eq!(file, 10. + SIDEBAR_TOGGLE_WIDTH + TITLEBAR_GAP);
        assert_eq!(view, file + FILE_MENU_WIDTH + TITLEBAR_GAP);
        assert_eq!(options, view + VIEW_MENU_WIDTH + TITLEBAR_GAP);
        assert_eq!(help, options + OPTIONS_MENU_WIDTH + TITLEBAR_GAP);

        for menu in [
            TopMenu::File,
            TopMenu::View,
            TopMenu::Options,
            TopMenu::Help,
        ] {
            assert_eq!(
                menu_anchor_x(menu, true) - titlebar_controls_start(true),
                menu_anchor_x(menu, false) - titlebar_controls_start(false),
            );
        }
    }

    #[test]
    fn sidebar_drag_target_straddles_the_hairline_without_adding_a_gutter() {
        let divider = Bounds::new(
            point(px(262.), px(36.)),
            size(px(SIDEBAR_DIVIDER_WIDTH), px(620.)),
        );
        let hit = sidebar_drag_bounds(divider);
        assert_eq!(divider.right(), px(263.));
        assert_eq!(hit.left(), px(260.));
        assert_eq!(hit.right(), px(265.));
        assert_eq!(hit.top(), divider.top());
        assert_eq!(hit.bottom(), divider.bottom());
    }

    #[test]
    fn macos_sidebar_toggle_clears_native_window_controls() {
        // 12pt inset, three 14pt dots at 23pt center spacing on a Retina Mac.
        let green_right = 12. + 2. * 23. + 14.;
        assert_eq!(titlebar_controls_start(true) - green_right, 12.);
        assert_eq!(titlebar_controls_start(false), 10.);
    }

    #[test]
    fn next_content_width_preset_cycles_expected_sequence() {
        assert_eq!(next_content_width_preset(640.0), 720.0);
        assert_eq!(next_content_width_preset(720.0), 880.0);
        assert_eq!(next_content_width_preset(880.0), 1080.0);
        assert_eq!(next_content_width_preset(1080.0), 1280.0);
        assert_eq!(next_content_width_preset(1280.0), 720.0);
        assert_eq!(next_content_width_preset(950.0), 1080.0);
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

    #[test]
    fn client_corner_radii_respects_server_and_tiling_edges() {
        assert_eq!(client_corner_radii(Decorations::Server), Corners::default());

        let floating = client_corner_radii(Decorations::Client {
            tiling: Tiling::default(),
        });
        assert_eq!(floating.top_left, CLIENT_SIDE_DECORATION_ROUNDING);
        assert_eq!(floating.top_right, CLIENT_SIDE_DECORATION_ROUNDING);
        assert_eq!(floating.bottom_left, CLIENT_SIDE_DECORATION_ROUNDING);
        assert_eq!(floating.bottom_right, CLIENT_SIDE_DECORATION_ROUNDING);

        let inner = inner_corner_radii(floating);
        assert_eq!(
            inner.top_left,
            CLIENT_SIDE_DECORATION_ROUNDING - CLIENT_SIDE_DECORATION_BORDER
        );

        // Half-snapped to left edge keeps only the right-side corners rounded when top/bottom untiled.
        let left_tiled = client_corner_radii(Decorations::Client {
            tiling: Tiling {
                left: true,
                ..Tiling::default()
            },
        });
        assert_eq!(left_tiled.top_left, px(0.0));
        assert_eq!(left_tiled.bottom_left, px(0.0));
        assert_eq!(left_tiled.top_right, CLIENT_SIDE_DECORATION_ROUNDING);
        assert_eq!(left_tiled.bottom_right, CLIENT_SIDE_DECORATION_ROUNDING);

        // Maximized/fully tiled has square corners and zero insets.
        let maximized = Decorations::Client {
            tiling: Tiling::tiled(),
        };
        assert_eq!(client_corner_radii(maximized), Corners::default());
        assert_eq!(client_content_insets(maximized), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn resize_edge_matches_edges_corners_and_skips_tiled_sides() {
        let win_size = size(px(1000.0), px(700.0));
        let shadow = CLIENT_SIDE_DECORATION_SHADOW;

        // Floating window: corners take precedence over edges; interior returns None.
        let floating = Tiling::default();
        assert_eq!(
            resize_edge(point(px(3.0), px(3.0)), shadow, win_size, floating),
            Some(ResizeEdge::TopLeft)
        );
        assert_eq!(
            resize_edge(point(px(996.0), px(696.0)), shadow, win_size, floating),
            Some(ResizeEdge::BottomRight)
        );
        assert_eq!(
            resize_edge(point(px(500.0), px(4.0)), shadow, win_size, floating),
            Some(ResizeEdge::Top)
        );
        assert_eq!(
            resize_edge(point(px(500.0), px(350.0)), shadow, win_size, floating),
            None
        );

        // Left-snapped window: tiled edges ignore resize, untiled right edge remains resizable.
        let left_snapped = Tiling {
            top: true,
            bottom: true,
            left: true,
            right: false,
        };
        assert_eq!(
            resize_edge(point(px(3.0), px(350.0)), shadow, win_size, left_snapped),
            None
        );
        assert_eq!(
            resize_edge(point(px(995.0), px(350.0)), shadow, win_size, left_snapped),
            Some(ResizeEdge::Right)
        );
    }
}
