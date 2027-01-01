//! Virtualized tree-view Files tab for the shared sidebar.
//!
//! Expands directories lazily on demand, watches only currently expanded directories
//! via `notify` (`NonRecursive`) for automatic zero-polling refreshes, and builds a flat
//! visible-row slice so GPUI's `uniform_list` stays fast on large workspaces.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Component;

use super::*;
use crate::watch::{FolderRefresh, FolderWatch};

const TREE_ROW_HEIGHT: f32 = 24.0;
const TREE_INDENT_STEP: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarTab {
    Files,
    Outline,
}

#[derive(Clone)]
struct Entry {
    name: OsString,
    directory: bool,
    hidden: bool,
    markdown: bool,
}

/// Returns `true` for recognized Markdown file extensions (case-insensitive, exact match).
pub(super) fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdown", "mkd", "mdx"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}

fn is_hidden_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Read one directory level without following symlinks or opening special files.
fn scan_folder(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for result in fs::read_dir(path)? {
        let entry = result?;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let directory = kind.is_dir();
        if !directory && !kind.is_file() {
            continue;
        }
        let hidden = is_hidden_name(&name);
        let markdown = !directory && is_markdown(Path::new(&name));
        entries.push(Entry {
            name,
            directory,
            hidden,
            markdown,
        });
    }
    // Sort directories first, then case-insensitive Unicode order with raw OS tie-breaker.
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry.name.to_string_lossy().to_lowercase(),
            entry.name.clone(),
        )
    });
    Ok(entries)
}

enum DirState {
    Loading,
    Ready(Arc<Vec<Entry>>),
    Failed(String),
}

enum NoticeKind {
    Loading,
    Empty,
    NoMarkdown,
    Failed(SharedString),
}

enum RowKind {
    Directory { expanded: bool },
    MarkdownFile,
    OtherFile,
    Notice(NoticeKind),
}

struct VisibleRow {
    path: PathBuf,
    normalized: PathBuf,
    name: SharedString,
    depth: u16,
    kind: RowKind,
}

pub(super) struct FolderBrowser {
    root: PathBuf,
    expanded: HashSet<PathBuf>,
    cache: HashMap<PathBuf, DirState>,
    visible_rows: Arc<Vec<VisibleRow>>,
    scroll: UniformListScrollHandle,
    generation: u64,
    dir_generations: HashMap<PathBuf, u64>,
    watcher: Option<FolderWatch>,
    _watch_task: Option<Task<()>>,
    /// Keep root path normalized once for fast active-file comparisons.
    normalized_root: PathBuf,
    cwd_snapshot: Option<PathBuf>,
}

/// Pure lexical path normalization (resolves `.` and `..` without touching the filesystem)
/// so active-file highlighting matches paths opened via relative CLI args or links.
fn normalize_lexical(path: &Path, cwd: Option<&Path>) -> PathBuf {
    let joined;
    let input = if path.is_relative() {
        if let Some(base) = cwd {
            joined = base.join(path);
            joined.as_path()
        } else {
            path
        }
    } else {
        path
    };
    let mut out = PathBuf::new();
    for comp in input.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a == b || (cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

fn build_visible_rows(
    root: &Path,
    expanded: &HashSet<PathBuf>,
    cache: &HashMap<PathBuf, DirState>,
    cwd: Option<&Path>,
    show_all_files: bool,
) -> Vec<VisibleRow> {
    let mut rows = Vec::new();
    let mut stack_guard = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn visit(
        dir: &Path,
        depth: u16,
        expanded: &HashSet<PathBuf>,
        cache: &HashMap<PathBuf, DirState>,
        cwd: Option<&Path>,
        show_all_files: bool,
        rows: &mut Vec<VisibleRow>,
        guard: &mut HashSet<PathBuf>,
    ) {
        if depth > 64 || !guard.insert(dir.to_path_buf()) {
            return;
        }
        match cache.get(dir) {
            None | Some(DirState::Loading) => {
                if depth == 0 {
                    rows.push(VisibleRow {
                        path: dir.to_path_buf(),
                        normalized: PathBuf::new(),
                        name: SharedString::default(),
                        depth,
                        kind: RowKind::Notice(NoticeKind::Loading),
                    });
                }
            }
            Some(DirState::Failed(err)) => {
                rows.push(VisibleRow {
                    path: dir.to_path_buf(),
                    normalized: PathBuf::new(),
                    name: SharedString::default(),
                    depth,
                    kind: RowKind::Notice(NoticeKind::Failed(SharedString::from(err.clone()))),
                });
            }
            Some(DirState::Ready(entries)) => {
                let mut visible_count = 0usize;
                for entry in entries.iter() {
                    if !show_all_files && (entry.hidden || (!entry.directory && !entry.markdown)) {
                        continue;
                    }
                    visible_count += 1;
                    let child_path = dir.join(&entry.name);
                    let normalized = normalize_lexical(&child_path, cwd);
                    let display = SharedString::from(entry.name.to_string_lossy().into_owned());
                    if entry.directory {
                        let is_open = expanded.contains(&child_path);
                        rows.push(VisibleRow {
                            path: child_path.clone(),
                            normalized,
                            name: display,
                            depth,
                            kind: RowKind::Directory { expanded: is_open },
                        });
                        if is_open {
                            visit(
                                &child_path,
                                depth + 1,
                                expanded,
                                cache,
                                cwd,
                                show_all_files,
                                rows,
                                guard,
                            );
                        }
                    } else {
                        let kind = if entry.markdown {
                            RowKind::MarkdownFile
                        } else {
                            RowKind::OtherFile
                        };
                        rows.push(VisibleRow {
                            path: child_path,
                            normalized,
                            name: display,
                            depth,
                            kind,
                        });
                    }
                }
                if depth == 0 && visible_count == 0 {
                    let notice = if show_all_files {
                        NoticeKind::Empty
                    } else {
                        NoticeKind::NoMarkdown
                    };
                    rows.push(VisibleRow {
                        path: dir.to_path_buf(),
                        normalized: PathBuf::new(),
                        name: SharedString::default(),
                        depth: 0,
                        kind: RowKind::Notice(notice),
                    });
                }
            }
        }
        guard.remove(dir);
    }

    visit(
        root,
        0,
        expanded,
        cache,
        cwd,
        show_all_files,
        &mut rows,
        &mut stack_guard,
    );
    rows
}

impl FolderBrowser {
    fn rebuild_rows(&mut self, show_all_files: bool) {
        let rows = build_visible_rows(
            &self.root,
            &self.expanded,
            &self.cache,
            self.cwd_snapshot.as_deref(),
            show_all_files,
        );
        self.visible_rows = Arc::new(rows);
    }

    fn has_expanded_subfolders(&self) -> bool {
        self.expanded.iter().any(|p| p != &self.root)
    }

    fn sync_watcher(&mut self) {
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.sync_dirs(&self.expanded);
        }
    }
}

impl MdViewApp {
    pub(super) fn prompt_open_folder(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menus();
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.i18n().prompt_open_folder.into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |view, cx| view.open_folder(path, cx));
                }
            }
        })
        .detach();
    }

    /// Opens a folder root in the tree sidebar without replacing the active document.
    pub fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.show_sidebar = true;
        self.sidebar_tab = SidebarTab::Files;

        let previous = self.folder.take();
        let generation = previous
            .as_ref()
            .map_or(1, |f| f.generation.wrapping_add(1));

        // Free potentially large old tree caches off the UI thread.
        if let Some(old) = previous {
            let old_data = (old.cache, old.visible_rows, old.expanded, old.dir_generations);
            cx.background_executor()
                .spawn(async move { drop(old_data) })
                .detach();
        }

        let cwd_snapshot = if path.is_relative() {
            std::env::current_dir().ok()
        } else {
            None
        };
        let normalized_root = normalize_lexical(&path, cwd_snapshot.as_deref());

        let mut expanded = HashSet::new();
        expanded.insert(path.clone());

        let mut cache = HashMap::new();
        cache.insert(path.clone(), DirState::Loading);

        let watcher = FolderWatch::new(&expanded).ok();
        let watch_task = watcher.as_ref().map(|w| {
            let events = w.events();
            cx.spawn(async move |this, cx| {
                while let Some(refresh) = events.changed(cx.background_executor()).await {
                    let keep_going = this
                        .update(cx, |view, cx| {
                            let Some(folder) =
                                view.folder.as_ref().filter(|f| f.generation == generation)
                            else {
                                return false;
                            };
                            let dirs: Vec<PathBuf> = match refresh {
                                FolderRefresh::All => folder.expanded.iter().cloned().collect(),
                                FolderRefresh::Dirs(dirs) => dirs
                                    .into_iter()
                                    .filter(|d| folder.expanded.contains(d))
                                    .collect(),
                            };
                            for dir in dirs {
                                view.scan_tree_dir(dir, generation, false, cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
        });

        let mut browser = FolderBrowser {
            root: path.clone(),
            expanded,
            cache,
            visible_rows: Arc::new(Vec::new()),
            scroll: UniformListScrollHandle::new(),
            generation,
            dir_generations: HashMap::new(),
            watcher,
            _watch_task: watch_task,
            normalized_root,
            cwd_snapshot,
        };
        browser.rebuild_rows(self.config.show_all_files);
        self.folder = Some(browser);
        self.scan_tree_dir(path, generation, true, cx);
        cx.notify();
    }

    fn scan_tree_dir(
        &mut self,
        dir: PathBuf,
        root_generation: u64,
        show_loading_if_missing: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self
            .folder
            .as_mut()
            .filter(|f| f.generation == root_generation)
        else {
            return;
        };
        if show_loading_if_missing && !folder.cache.contains_key(&dir) {
            folder.cache.insert(dir.clone(), DirState::Loading);
        }
        let dir_gen = folder
            .dir_generations
            .get(&dir)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        folder.dir_generations.insert(dir.clone(), dir_gen);

        let dir_for_bg = dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { scan_folder(&dir_for_bg).map(Arc::new) })
                .await;
            let _ = this.update(cx, |view, cx| {
                let show_all = view.config.show_all_files;
                let Some(folder) = view
                    .folder
                    .as_mut()
                    .filter(|f| f.generation == root_generation)
                else {
                    return;
                };
                if folder.dir_generations.get(&dir).copied() != Some(dir_gen) {
                    return;
                }
                let next_state = match result {
                    Ok(entries) => DirState::Ready(entries),
                    Err(err) => DirState::Failed(err.to_string()),
                };
                let old_state = folder.cache.insert(dir.clone(), next_state);
                if matches!(&old_state, Some(DirState::Ready(entries)) if entries.len() > 256) {
                    cx.background_executor()
                        .spawn(async move { drop(old_state) })
                        .detach();
                }
                // Prune expanded state for subdirectories that were removed on disk.
                if let Some(DirState::Ready(entries)) = folder.cache.get(&dir) {
                    let existing_dirs: HashSet<PathBuf> = entries
                        .iter()
                        .filter(|e| e.directory)
                        .map(|e| dir.join(&e.name))
                        .collect();
                    let stale: Vec<PathBuf> = folder
                        .expanded
                        .iter()
                        .filter(|p| {
                            p.parent() == Some(dir.as_path()) && !existing_dirs.contains(*p)
                        })
                        .cloned()
                        .collect();
                    if !stale.is_empty() {
                        for removed in stale {
                            folder.expanded.retain(|p| !p.starts_with(&removed));
                            folder.cache.retain(|k, _| !k.starts_with(&removed));
                        }
                        folder.sync_watcher();
                    }
                }
                folder.rebuild_rows(show_all);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_tree_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let show_all = self.config.show_all_files;
        let Some(folder) = self.folder.as_mut() else {
            return;
        };
        if folder.expanded.contains(&dir) {
            folder.expanded.remove(&dir);
            folder.sync_watcher();
            folder.rebuild_rows(show_all);
            cx.notify();
            return;
        }
        let generation = folder.generation;
        let needs_scan = !matches!(folder.cache.get(&dir), Some(DirState::Ready(_)));
        folder.expanded.insert(dir.clone());
        folder.sync_watcher();
        folder.rebuild_rows(show_all);
        if needs_scan {
            self.scan_tree_dir(dir, generation, true, cx);
        }
        cx.notify();
    }

    fn collapse_all_tree_dirs(&mut self, cx: &mut Context<Self>) {
        let show_all = self.config.show_all_files;
        if let Some(folder) = self.folder.as_mut() {
            folder.expanded.clear();
            folder.expanded.insert(folder.root.clone());
            folder.sync_watcher();
            folder.rebuild_rows(show_all);
            cx.notify();
        }
    }

    /// Rebuilds the visible file tree immediately after `show_all_files` changes.
    pub(super) fn refresh_folder_filter(&mut self) {
        let show_all = self.config.show_all_files;
        if let Some(folder) = self.folder.as_mut() {
            folder.rebuild_rows(show_all);
        }
    }

    pub(super) fn active_sidebar_tab(&self) -> SidebarTab {
        if self.outline.is_empty() {
            SidebarTab::Files
        } else {
            self.sidebar_tab
        }
    }

    pub(super) fn render_sidebar_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let mut tabs = div().flex().items_center().gap(px(4.));
        for tab in [SidebarTab::Files, SidebarTab::Outline] {
            let active = self.active_sidebar_tab() == tab;
            let enabled = tab == SidebarTab::Files || !self.outline.is_empty();
            let (id, icon) = match tab {
                SidebarTab::Files => ("files-tab", Icon::Folder),
                SidebarTab::Outline => ("outline-tab", Icon::ListTree),
            };
            let fg = hsla_from_rgb(if active {
                chrome.text
            } else {
                chrome.text_muted
            });
            tabs = tabs.child(
                div()
                    .id(id)
                    .group(id)
                    .w(px(28.))
                    .h(px(24.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |el| el.bg(hsla_from_rgb(chrome.active_bg)))
                    .when(!enabled, |el| el.opacity(0.4))
                    .when(enabled && !active, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sidebar_tab = tab;
                                cx.notify();
                            }))
                    })
                    .child(icon_svg(icon, 15., fg).when(enabled && !active, |el| {
                        el.group_hover(id, move |s| s.text_color(hsla_from_rgb(chrome.text)))
                    })),
            );
        }
        tabs.into_any_element()
    }

    pub(super) fn render_folder_toolbar(
        &self,
        folder: &FolderBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.theme.chrome;
        let name = folder
            .root
            .file_name()
            .unwrap_or(folder.root.as_os_str())
            .to_string_lossy()
            .to_uppercase();
        let can_collapse = folder.has_expanded_subfolders();

        let icon_btn = |id: &'static str, icon: Icon| {
            div()
                .id(id)
                .group(id)
                .size(px(20.))
                .flex_shrink_0()
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                .child(
                    icon_svg(icon, 13., hsla_from_rgb(chrome.text_muted)).group_hover(id, move |s| {
                        s.text_color(hsla_from_rgb(chrome.text))
                    }),
                )
        };

        div()
            .w_full()
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border_subtle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child(name),
            )
            .when(can_collapse, |el| {
                el.child(
                    icon_btn("folder-collapse-all", Icon::CollapseAll)
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_all_tree_dirs(cx))),
                )
            })
            .child(
                icon_btn("folder-switch", Icon::FolderPlus)
                    .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_folder_list(
        &self,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<&UniformListScrollHandle>) {
        let chrome = self.theme.chrome;
        let locale = self.locale();
        let t = locale.strings();
        let Some(folder) = &self.folder else {
            let empty = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(16.))
                .child(icon_svg(
                    Icon::Folder,
                    28.,
                    hsla_from_rgb(chrome.text_muted).opacity(0.55),
                ))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .child(t.no_folder_opened),
                )
                .child(
                    div()
                        .id("sidebar-open-folder")
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .bg(hsla_from_rgb(chrome.active_bg))
                        .border_1()
                        .border_color(hsla_from_rgb(chrome.border))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx)))
                        .child(icon_svg(Icon::FolderPlus, 14., hsla_from_rgb(chrome.text)))
                        .child(t.open_folder),
                );
            return (empty.into_any_element(), None);
        };

        let rows = Arc::clone(&folder.visible_rows);
        let cwd = if self.current_path.as_deref().is_some_and(Path::is_relative) {
            std::env::current_dir().ok()
        } else {
            folder.cwd_snapshot.clone()
        };
        let active = self
            .current_path
            .as_deref()
            .map(|p| normalize_lexical(p, cwd.as_deref()));
        let app = cx.entity().downgrade();
        let root_norm = folder.normalized_root.clone();
        let use_root_norm = folder.cwd_snapshot.is_none() && cwd.is_some();

        let list = uniform_list("folder-list", rows.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let row = &rows[ix];
                    if let RowKind::Notice(notice) = &row.kind {
                        let msg: SharedString = match notice {
                            NoticeKind::Loading => SharedString::from(t.loading_folder),
                            NoticeKind::Empty => SharedString::from(t.folder_empty),
                            NoticeKind::NoMarkdown => SharedString::from(t.folder_no_markdown),
                            NoticeKind::Failed(err) => {
                                SharedString::from(locale.fmt_could_not_read_folder(err))
                            }
                        };
                        return div()
                            .id(SharedString::from(format!("folder-row-{ix}")))
                            .w_full()
                            .h(px(TREE_ROW_HEIGHT))
                            .pl(px(12. + f32::from(row.depth) * TREE_INDENT_STEP))
                            .pr(px(8.))
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .text_color(hsla_from_rgb(chrome.text_muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(msg)
                            .into_any_element();
                    }

                    let selected = active.as_ref().is_some_and(|a| {
                        if use_root_norm && row.normalized.is_relative() {
                            paths_equal(a, &root_norm.join(&row.normalized))
                        } else {
                            paths_equal(a, &row.normalized)
                        }
                    });
                    let is_dir = matches!(row.kind, RowKind::Directory { .. });
                    let is_expanded = matches!(row.kind, RowKind::Directory { expanded: true });
                    let is_md = matches!(row.kind, RowKind::MarkdownFile);

                    let icon = match row.kind {
                        RowKind::Directory { expanded: true } => Icon::FolderOpen,
                        RowKind::Directory { expanded: false } => Icon::Folder,
                        RowKind::MarkdownFile => Icon::Markdown,
                        RowKind::OtherFile => Icon::File,
                        RowKind::Notice(_) => Icon::File,
                    };
                    let icon_color = if selected {
                        hsla_from_rgb(chrome.accent)
                    } else if is_dir || is_md {
                        hsla_from_rgb(chrome.text_muted)
                    } else {
                        hsla_from_rgb(chrome.text_muted).opacity(0.65)
                    };
                    let text_color = if selected || is_dir || is_md {
                        hsla_from_rgb(chrome.text)
                    } else {
                        hsla_from_rgb(chrome.text_muted)
                    };

                    let path = row.path.clone();
                    let app = app.clone();
                    let mut el = div()
                        .id(SharedString::from(format!("folder-row-{ix}")))
                        .relative()
                        .w_full()
                        .h(px(TREE_ROW_HEIGHT))
                        .px(px(6.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(text_color)
                        .when(selected, |el| {
                            el.bg(hsla_from_rgb(chrome.active_bg))
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!selected, |el| {
                            el.hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        })
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |view, cx| {
                                if is_dir {
                                    view.toggle_tree_dir(path.clone(), cx);
                                } else {
                                    view.open_path(path.clone(), None, window, cx);
                                }
                            });
                        });

                    // Subtle Zed/VSCode-style vertical indent guides for nested levels.
                    if row.depth > 0 {
                        for level in 0..row.depth {
                            let guide_x = 12. + f32::from(level) * TREE_INDENT_STEP;
                            el = el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(guide_x))
                                    .w(px(1.))
                                    .bg(hsla_from_rgb(chrome.border_subtle)),
                            );
                        }
                        el = el.pl(px(6. + f32::from(row.depth) * TREE_INDENT_STEP));
                    }

                    // Disclosure chevron for folders, matching spacer for files.
                    let chevron = if is_dir {
                        div()
                            .w(px(13.))
                            .h(px(13.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_svg(
                                if is_expanded {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                11.,
                                hsla_from_rgb(chrome.text_muted),
                            ))
                    } else {
                        div().w(px(13.)).h(px(13.)).flex_shrink_0()
                    };

                    el.child(chevron)
                        .child(icon_svg(icon, 14., icon_color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(row.name.clone()),
                        )
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .py(px(4.))
        .px(px(4.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 2.))
        .track_scroll(&folder.scroll);
        (list.into_any_element(), Some(&folder.scroll))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_extensions_are_case_insensitive_and_exact() {
        for name in [
            "notes.md",
            "README.MARKDOWN",
            "abc.mdown",
            "教程.MkD",
            "post.MDX",
        ] {
            assert!(is_markdown(Path::new(name)));
        }
        for name in [".md", "LICENSE", "test.txt", "notes.md.bak", "img.png"] {
            assert!(!is_markdown(Path::new(name)));
        }
    }

    #[test]
    fn lexical_normalization_matches_relative_and_parent_segments() {
        let cwd = Path::new("/workspace/book");
        assert_eq!(
            normalize_lexical(Path::new("./README.md"), Some(cwd)),
            PathBuf::from("/workspace/book/README.md")
        );
        assert_eq!(
            normalize_lexical(Path::new("/workspace/book/sub/../README.md"), Some(cwd)),
            PathBuf::from("/workspace/book/README.md")
        );
    }

    #[test]
    fn tree_filters_hidden_and_non_markdown_unless_show_all_enabled() {
        let root = std::env::temp_dir().join(format!(
            "mdview-tree-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("chapters")).unwrap();
        fs::write(root.join("intro.md"), []).unwrap();
        fs::write(root.join("notes.txt"), []).unwrap();
        fs::write(root.join(".hidden.md"), []).unwrap();
        fs::write(root.join("chapters/ch1.md"), []).unwrap();
        fs::write(root.join("chapters/diagram.png"), []).unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();

        let mut cache = HashMap::new();
        cache.insert(root.clone(), DirState::Ready(Arc::new(scan_folder(&root).unwrap())));
        cache.insert(
            root.join("chapters"),
            DirState::Ready(Arc::new(scan_folder(&root.join("chapters")).unwrap())),
        );
        let mut expanded = HashSet::new();
        expanded.insert(root.clone());
        expanded.insert(root.join("chapters"));

        let filtered = build_visible_rows(&root, &expanded, &cache, None, false);
        let filtered_names: Vec<_> = filtered
            .iter()
            .map(|r| (r.depth, r.name.to_string()))
            .collect();
        assert_eq!(
            filtered_names,
            vec![
                (0, "chapters".to_string()),
                (1, "ch1.md".to_string()),
                (0, "intro.md".to_string()),
            ]
        );

        let all = build_visible_rows(&root, &expanded, &cache, None, true);
        let all_names: Vec<_> = all.iter().map(|r| (r.depth, r.name.to_string())).collect();
        assert_eq!(
            all_names,
            vec![
                (0, ".git".to_string()),
                (0, "chapters".to_string()),
                (1, "ch1.md".to_string()),
                (1, "diagram.png".to_string()),
                (0, ".hidden.md".to_string()),
                (0, "intro.md".to_string()),
                (0, "notes.txt".to_string()),
            ]
        );

        fs::remove_dir_all(&root).unwrap();
    }
}
