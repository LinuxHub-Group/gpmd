//! Library sidebar. File operations and document lifetime belong to MdViewApp;
//! everything tied to a library (including subscriptions) lives in FolderBrowser.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::ScrollStrategy;
use mdview::catalog::Mode;

use super::*;

#[path = "folder/controls.rs"]
pub(super) mod controls;
#[path = "folder/panel.rs"]
mod panel;
#[path = "folder/tree.rs"]
mod tree;
#[path = "folder/watch.rs"]
mod watch;

use controls::RowMenu;
use panel::SearchPanel;
use tree::{same_path, Branches, Row, Snapshot};
use watch::LibraryWatch;

pub(super) fn is_markdown(path: &Path) -> bool {
    tree::is_markdown(path)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarTab {
    Files,
    Outline,
}

/// Dropping a foreground task cancels its receiver, not necessarily a running
/// blocking read. Also signal the worker and use its flag as a unique job ID.
struct Job {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct FolderBrowser {
    root: PathBuf,
    show_all: Arc<AtomicBool>,
    branches: Branches,
    snapshot: Arc<Snapshot>,
    scroll: UniformListScrollHandle,
    active: Option<PathBuf>,
    reveal: bool,
    invalidate_all: bool,
    invalid: HashSet<PathBuf>,
    scan: Option<Job>,
    panel: Option<SearchPanel>,
    menu: Option<RowMenu>,
    _watch: Task<()>,
    watch_failed: bool,
}

impl FolderBrowser {
    fn rebuild(&mut self, cx: &mut Context<MdViewApp>) {
        let root = self.root.clone();
        let branches = self.branches.clone();
        let show_all = self.show_all.load(Ordering::Relaxed);
        // Keep invalidations until a *successful* publication. A second click or
        // notification can supersede this request while it is reading a folder.
        let cached = if self.invalidate_all {
            Arc::default()
        } else {
            self.snapshot.clone()
        };
        let invalid = self.invalid.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let id = cancel.clone();
        let work = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let next = cx
                .background_executor()
                .spawn(async move {
                    Arc::new(cached.rebuild(&root, &branches, &invalid, show_all, &work))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let Some(folder) = view.folder.as_mut() else {
                    return;
                };
                if !folder
                    .scan
                    .as_ref()
                    .is_some_and(|job| Arc::ptr_eq(&job.cancel, &id))
                {
                    return;
                }
                folder.scan = None;
                folder.invalid.clear();
                folder.invalidate_all = false;
                folder.branches.retain_visible(&next);
                if folder.reveal {
                    if let Some(index) = folder.active.as_deref().and_then(|p| next.index(p)) {
                        folder.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                    }
                    folder.reveal = false;
                }
                let previous = std::mem::replace(&mut folder.snapshot, next);
                cx.background_executor()
                    .spawn(async move {
                        drop(previous);
                    })
                    .detach();
                cx.notify();
            });
        });
        self.scan = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn watch(root: PathBuf, show_all: Arc<AtomicBool>, cx: &mut Context<MdViewApp>) -> Task<()> {
        let watch = LibraryWatch::new(root, show_all, cx.background_executor());
        cx.spawn(async move |this, cx| {
            while let Some(changes) = watch.changed(cx.background_executor()).await {
                if this
                    .update(cx, |view, cx| {
                        let Some(folder) = view.folder.as_mut() else {
                            return;
                        };
                        folder.watch_failed |= changes.failed;
                        folder.invalidate_all |= changes.all;
                        for path in changes.directories {
                            if folder.invalid.len() >= 256 {
                                folder.invalidate_all = true;
                                break;
                            }
                            if folder.scan.is_some() || folder.snapshot.has_directory(&path) {
                                folder.invalid.insert(path);
                            }
                        }
                        if folder.invalidate_all || !folder.invalid.is_empty() {
                            folder.rebuild(cx);
                        }
                        if changes.search || changes.all {
                            if let Some(panel) = &mut folder.panel {
                                panel.refresh(&folder.root, folder.active.as_deref(), cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }
}

impl MdViewApp {
    pub fn prompt_open_folder(&mut self, cx: &mut Context<Self>) {
        self.pick_library(None, cx);
    }

    fn pick_library(
        &mut self,
        search: Option<(Mode, gpui::AnyWindowHandle)>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_menus();
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |view, cx| view.open_folder(path, cx));
                    if let Some((mode, handle)) = search {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = this
                                .update(cx, |view, cx| view.start_library_search(mode, window, cx));
                        });
                    }
                }
            }
        })
        .detach();
    }

    pub fn library_root(&self) -> Option<&Path> {
        self.folder.as_ref().map(|folder| folder.root.as_path())
    }

    /// Replacing the browser cancels its scan, query, input and native watch.
    /// Open documents and their independent file watchers are unaffected.
    pub fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.show_sidebar = true;
        self.sidebar_tab = SidebarTab::Files;
        if let Some(previous) = self.folder.take() {
            let snapshot = previous.snapshot;
            cx.background_executor()
                .spawn(async move {
                    drop(snapshot);
                })
                .detach();
        }
        let root = workspace::note_path(path);
        self.visit_shelf(&root, true, cx);
        let show_all = Arc::new(AtomicBool::new(self.config.show_all_files));
        self.folder = Some(FolderBrowser {
            _watch: FolderBrowser::watch(root.clone(), show_all.clone(), cx),
            show_all,
            root,
            branches: Branches::default(),
            snapshot: Arc::default(),
            scroll: UniformListScrollHandle::new(),
            active: None,
            reveal: false,
            invalidate_all: true,
            invalid: HashSet::new(),
            scan: None,
            panel: None,
            menu: None,
            watch_failed: false,
        });
        self.library_file_changed(cx);
    }

    pub fn refresh_library(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = &mut self.folder else {
            return;
        };
        if folder.watch_failed {
            folder.watch_failed = false;
            folder._watch = FolderBrowser::watch(folder.root.clone(), folder.show_all.clone(), cx);
        }
        folder.invalidate_all = true;
        folder.rebuild(cx);
        if let Some(panel) = &mut folder.panel {
            panel.refresh(&folder.root, folder.active.as_deref(), cx);
        }
    }

    pub fn library_file_changed(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = &mut self.folder else {
            return;
        };
        let active = self.current_path.clone().map(workspace::note_path);
        let changed = active != folder.active;
        folder.active = active;
        if let Some(panel) = &mut folder.panel {
            if panel.mode == Mode::Backlinks && changed {
                panel.run(&folder.root, folder.active.as_deref(), cx);
            }
        }
        if let Some(file) = folder
            .active
            .as_deref()
            .filter(|p| p.starts_with(&folder.root))
        {
            if let Some(index) = folder.snapshot.index(file) {
                if changed {
                    folder.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                }
            } else if changed {
                folder.branches.reveal(&folder.root, file);
                folder.reveal = true;
                // A freshly created file can predate its filesystem notification.
                folder.invalidate_all = true;
            }
        }
        if folder.invalidate_all {
            folder.rebuild(cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_folder_filter(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = &mut self.folder {
            folder
                .show_all
                .store(self.config.show_all_files, Ordering::Relaxed);
            folder.menu = None;
            folder.rebuild(cx);
        }
    }

    fn collapse_all_tree_dirs(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = &mut self.folder {
            folder.branches = Branches::default();
            folder.reveal = false;
            folder.scroll.scroll_to_item(0, ScrollStrategy::Top);
            folder.rebuild(cx);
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
        let mut tabs = div().w_full().flex().items_center().min_w_0().gap(px(4.));
        for tab in [SidebarTab::Files, SidebarTab::Outline] {
            let active = self.active_sidebar_tab() == tab;
            let enabled = tab == SidebarTab::Files || !self.outline.is_empty();
            let (id, icon, label) = match tab {
                SidebarTab::Files => ("files-tab", Icon::Folder, "Files"),
                SidebarTab::Outline => ("outline-tab", Icon::ListTree, "Outline"),
            };
            let color = if active {
                chrome.text
            } else {
                chrome.text_muted
            };
            tabs = tabs.child(
                div()
                    .id(id)
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .tooltip(controls::tip(self.theme, label))
                    .rounded(px(4.))
                    .w(px(28.))
                    .h(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |el| el.bg(hsla_from_rgb(chrome.active_bg)))
                    .when(!enabled, |el| el.opacity(0.5))
                    .when(enabled && !active, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.library_input_focused(window, cx) {
                                    this.focus_handle.focus(window, cx);
                                }
                                this.sidebar_tab = tab;
                                cx.notify();
                            }))
                    })
                    .child(icon_svg(icon, 15., hsla_from_rgb(color))),
            );
        }
        if self.active_sidebar_tab() == SidebarTab::Files {
            tabs = tabs.child(div().flex_1());
            if let Some(folder) = &self.folder {
                let parent = folder.root.clone();
                tabs = tabs
                    .child(
                        controls::button(self.theme, "library-new", Icon::Plus, "New note")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.request_new(parent.clone(), false, window, cx)
                            })),
                    )
                    .child(
                        controls::button(
                            self.theme,
                            "library-search",
                            Icon::Search,
                            "Search library: names, text, tags and backlinks",
                        )
                        .when(folder.panel.is_some(), |el| {
                            el.bg(hsla_from_rgb(chrome.active_bg))
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mode = this
                                .folder
                                .as_ref()
                                .and_then(|f| f.panel.as_ref())
                                .map_or(Mode::Files, |p| p.mode);
                            this.start_library_search(mode, window, cx);
                        })),
                    );
            }
            tabs = tabs.child(
                controls::button(
                    self.theme,
                    "folder-switch",
                    Icon::FolderOpen,
                    "Open folder…",
                )
                .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx))),
            );
        }
        tabs.into_any_element()
    }

    pub(super) fn render_folder_list(
        &self,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<&UniformListScrollHandle>) {
        let chrome = self.theme.chrome;
        let Some(folder) = &self.folder else {
            let open = div()
                .id("sidebar-open-folder")
                .px(px(10.))
                .py(px(6.))
                .border_1()
                .border_color(hsla_from_rgb(chrome.border))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .text_size(px(12.5))
                .bg(hsla_from_rgb(chrome.active_bg))
                .cursor_pointer()
                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx)))
                .child(icon_svg(Icon::FolderPlus, 14., hsla_from_rgb(chrome.text)))
                .child("Open Folder…");
            let empty = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(icon_svg(
                    Icon::Folder,
                    28.,
                    hsla_from_rgb(chrome.text_muted).opacity(0.55),
                ))
                .child("No folder opened")
                .child(open);
            return (empty.into_any_element(), None);
        };
        if let Some(panel) = &folder.panel {
            return panel.render_results(folder, self.theme, self.workspace.hit_line, cx);
        }
        if folder.snapshot.rows.is_empty() {
            return (
                div()
                    .p(px(12.))
                    .text_size(px(12.))
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child("Reading folder…")
                    .into_any_element(),
                None,
            );
        }
        let snapshot = folder.snapshot.clone();
        let active = folder.active.clone();
        let theme = self.theme;
        let max_indent = (self.config.sidebar_width - 138.).max(12.);
        let app = cx.weak_entity();
        let list = uniform_list("folder-list", snapshot.rows.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let (path, directory, open, depth) = match &snapshot.rows[ix] {
                        Row::Hint { text, depth } => {
                            return div()
                                .id(("tree-hint", ix))
                                .w_full()
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .pl(px(7. + (*depth as f32 * 12.).min(max_indent)))
                                .text_size(px(11.5))
                                .text_color(hsla_from_rgb(chrome.text_muted))
                                .tooltip(controls::tip(theme, text.clone()))
                                .child(controls::label(text.clone()));
                        }
                        Row::Item {
                            path,
                            directory,
                            open,
                            depth,
                        } => (path.clone(), *directory, *open, *depth),
                    };
                    let markdown = !directory && is_markdown(&path);
                    let icon = match (directory, open) {
                        (true, true) => Icon::FolderOpen,
                        (true, false) => Icon::Folder,
                        _ if markdown => Icon::Markdown,
                        _ => Icon::File,
                    };
                    let selected = active.as_deref().is_some_and(|p| same_path(p, &path));
                    let name = controls::file_name(&path);
                    let more = controls::more(theme, &app, &path, directory);
                    let right_click = controls::right_click(&app, &path, directory);
                    let app = app.clone();
                    div()
                        .id(("tree-row", ix))
                        .w_full()
                        .h(px(24.))
                        .rounded(px(4.))
                        .relative()
                        .children(
                            (0..depth)
                                .take_while(|level| *level as f32 * 12. < max_indent)
                                .map(|level| {
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(px(8. + level as f32 * 12.))
                                        .w(px(1.))
                                        .bg(hsla_from_rgb(chrome.border_subtle))
                                }),
                        )
                        .pl(px(3. + (depth as f32 * 12.).min(max_indent)))
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(hsla_from_rgb(if directory || markdown {
                            chrome.text
                        } else {
                            chrome.text_muted
                        }))
                        .when(selected, |el| {
                            el.bg(hsla_from_rgb(chrome.active_bg))
                                .text_color(hsla_from_rgb(chrome.accent))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        .on_mouse_down(MouseButton::Right, right_click)
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |view, cx| {
                                if directory {
                                    let Some(folder) = &mut view.folder else {
                                        return;
                                    };
                                    folder.reveal = false;
                                    if folder.branches.toggle(&folder.root, &path) {
                                        folder.rebuild(cx);
                                    } else {
                                        view.set_transient_notice(
                                            "Tree limit reached. Collapse a folder or use search.",
                                            cx,
                                        );
                                    }
                                } else if markdown {
                                    view.open_at_line(path.to_path_buf(), 0, window, cx);
                                } else {
                                    view.open_path(path.to_path_buf(), None, window, cx);
                                }
                            });
                        })
                        .child(div().w(px(11.)).flex_none().when(directory, |el| {
                            el.child(icon_svg(
                                if open {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                11.,
                                hsla_from_rgb(chrome.text_muted),
                            ))
                        }))
                        .child(icon_svg(
                            icon,
                            14.,
                            hsla_from_rgb(if directory || selected {
                                chrome.accent
                            } else {
                                chrome.text_muted
                            }),
                        ))
                        .child(
                            controls::label(name.clone())
                                .id("tree-name")
                                .ml(px(2.))
                                .tooltip(controls::tip(theme, name)),
                        )
                        .child(more)
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .p(px(5.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 2.))
        .track_scroll(&folder.scroll);
        (list.into_any_element(), Some(&folder.scroll))
    }
}
