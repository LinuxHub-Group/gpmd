//! Files tab of the shared sidebar. Keep just one directory listing, independent
//! of the document loader so opening a file never resets the browser or its scroll.

use std::ffi::OsString;
use std::fs;
use std::io;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarTab {
    Files,
    Outline,
}

struct Entry {
    name: OsString,
    directory: bool,
}

fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdown", "mkd", "mdx"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}

/// Read only the requested level. Do not follow symlinks or open special files.
fn scan_folder(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for result in fs::read_dir(path)? {
        let entry = result?;
        let Ok(kind) = entry.file_type() else {
            // An individual entry may have disappeared during the scan.
            continue;
        };
        let name = entry.file_name();
        if kind.is_dir() || (kind.is_file() && is_markdown(Path::new(&name))) {
            entries.push(Entry {
                name,
                directory: kind.is_dir(),
            });
        }
    }
    // Compute Unicode sort keys once, retaining the original OS names for opens
    // and as a deterministic tie-breaker on case-sensitive file systems.
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry.name.to_string_lossy().to_lowercase(),
            entry.name.clone(),
        )
    });
    Ok(entries)
}

enum Listing {
    Loading,
    Ready(Arc<Vec<Entry>>),
    Failed(String),
}

pub(super) struct FolderBrowser {
    root: PathBuf,
    path: PathBuf,
    listing: Listing,
    scroll: UniformListScrollHandle,
    generation: u64,
    _scan: Task<()>,
}

fn parent_in_root<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    path.parent().filter(|parent| parent.starts_with(root))
}

/// Pure lexical path normalization (resolves `.` and `..` without touching the filesystem)
/// so active-file highlighting still matches paths opened via relative CLI args or links.
fn normalize_lexical(path: &Path, cwd: Option<&Path>) -> PathBuf {
    use std::path::Component;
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

impl MdViewApp {
    pub(super) fn prompt_open_folder(&mut self, cx: &mut Context<Self>) {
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
                }
            }
        })
        .detach();
    }

    /// Set a new browser root without replacing the document being read.
    pub fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.browse_folder(path.clone(), path, cx);
    }

    fn browse_folder(&mut self, root: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        self.dismiss_menus();
        self.show_sidebar = true;
        self.sidebar_tab = SidebarTab::Files;
        let directory = path.clone();
        // Cancel the old receiver and free potentially large listings off-thread.
        // Keep a separate generation from open_path, even for same-path refreshes.
        let previous = self.folder.take();
        let generation = previous
            .as_ref()
            .map_or(1, |f| f.generation.wrapping_add(1));
        let same_dir = previous
            .as_ref()
            .is_some_and(|f| f.root == root && f.path == path);
        let (scroll, initial_listing, previous_listing) = match previous {
            Some(folder) if same_dir => (folder.scroll, folder.listing, None),
            Some(folder) => (
                UniformListScrollHandle::new(),
                Listing::Loading,
                Some(folder.listing),
            ),
            None => (UniformListScrollHandle::new(), Listing::Loading, None),
        };
        let scan = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    drop(previous_listing);
                    scan_folder(&directory).map(Arc::new)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(folder) = view.folder.as_mut().filter(|f| f.generation == generation) {
                    let old_listing = std::mem::replace(
                        &mut folder.listing,
                        match result {
                            Ok(entries) => Listing::Ready(entries),
                            Err(err) => Listing::Failed(format!("Could not read folder: {err}")),
                        },
                    );
                    if matches!(&old_listing, Listing::Ready(entries) if entries.len() > 256) {
                        cx.background_executor()
                            .spawn(async move {
                                drop(old_listing);
                            })
                            .detach();
                    }
                    cx.notify();
                }
            });
        });
        self.folder = Some(FolderBrowser {
            root,
            path,
            listing: initial_listing,
            scroll,
            generation,
            _scan: scan,
        });
        cx.notify();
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
        let mut tabs = div().flex().items_center().min_w_0().gap(px(2.));
        for tab in [SidebarTab::Files, SidebarTab::Outline] {
            let active = self.active_sidebar_tab() == tab;
            let enabled = tab == SidebarTab::Files || !self.outline.is_empty();
            let (id, label) = match tab {
                SidebarTab::Files => ("files-tab", "Files".to_owned()),
                SidebarTab::Outline => (
                    "outline-tab",
                    if self.config.sidebar_width >= 200. && enabled {
                        format!("Outline ({})", self.outline.len())
                    } else {
                        "Outline".to_owned()
                    },
                ),
            };
            tabs = tabs.child(
                div()
                    .id(id)
                    .rounded(px(4.))
                    .px(px(7.))
                    .py(px(3.))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .when(active, |el| {
                        el.bg(hsla_from_rgb(chrome.active_bg))
                            .text_color(hsla_from_rgb(chrome.text))
                    })
                    .when(!enabled, |el| el.opacity(0.5))
                    .when(enabled && !active, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sidebar_tab = tab;
                                cx.notify();
                            }))
                    })
                    .child(label),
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
            .path
            .file_name()
            .unwrap_or(folder.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let button = |id: &'static str, icon, path: &Path| {
            let root = folder.root.clone();
            let path = path.to_path_buf();
            div()
                .id(id)
                .size(px(22.))
                .flex_shrink_0()
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.browse_folder(root.clone(), path.clone(), cx);
                }))
                .child(icon_svg(icon, 14., hsla_from_rgb(chrome.text_muted)))
        };
        div()
            .w_full()
            .h(px(32.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(8.))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border_subtle))
            .when_some(parent_in_root(&folder.root, &folder.path), |el, parent| {
                el.child(button("folder-up", Icon::ArrowUp, parent))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child(name),
            )
            .child(button("folder-refresh", Icon::RotateCcw, &folder.path))
            .into_any_element()
    }

    pub(super) fn render_folder_list(
        &self,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<&UniformListScrollHandle>) {
        let chrome = self.theme.chrome;
        let message = |text: String| {
            (
                div()
                    .w_full()
                    .p(px(14.))
                    .text_size(px(12.))
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child(text)
                    .into_any_element(),
                None,
            )
        };
        let Some(folder) = &self.folder else {
            let open = div()
                .id("sidebar-open-folder")
                .m(px(8.))
                .p(px(8.))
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
                .child(icon_svg(Icon::Folder, 15., hsla_from_rgb(chrome.text)))
                .child("Open Folder…");
            return (open.into_any_element(), None);
        };
        let entries = match &folder.listing {
            Listing::Loading => return message("Loading folder…".to_owned()),
            Listing::Failed(error) => return message(error.clone()),
            Listing::Ready(entries) if entries.is_empty() => {
                return message("No Markdown files or subfolders.".to_owned())
            }
            Listing::Ready(entries) => Arc::clone(entries),
        };
        let parent = folder.path.clone();
        let needs_cwd = parent.is_relative()
            || self.current_path.as_deref().is_some_and(Path::is_relative);
        let cwd = needs_cwd.then(|| std::env::current_dir().ok()).flatten();
        let normalized_parent = normalize_lexical(&parent, cwd.as_deref());
        let active = self
            .current_path
            .as_deref()
            .map(|p| normalize_lexical(p, cwd.as_deref()));
        let app = cx.entity().downgrade();
        let list = uniform_list("folder-list", entries.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let entry = &entries[ix];
                    let path = parent.join(&entry.name);
                    let normalized = normalized_parent.join(&entry.name);
                    let selected = active.as_ref().is_some_and(|a| {
                        a == &normalized
                            || (cfg!(windows)
                                && a.as_os_str().eq_ignore_ascii_case(normalized.as_os_str()))
                    });
                    let directory = entry.directory;
                    let icon = if directory {
                        Icon::Folder
                    } else {
                        Icon::FileText
                    };
                    let app = app.clone();
                    div()
                        .id(SharedString::from(format!("folder-row-{ix}")))
                        .w_full()
                        .h(px(28.))
                        .px(px(7.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(hsla_from_rgb(chrome.text))
                        .when(selected, |el| {
                            el.bg(hsla_from_rgb(chrome.active_bg))
                                .text_color(hsla_from_rgb(chrome.accent))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |view, cx| {
                                if directory {
                                    if let Some(folder) = &view.folder {
                                        view.browse_folder(folder.root.clone(), path.clone(), cx);
                                    }
                                } else {
                                    view.open_path(path.clone(), None, window, cx);
                                }
                            });
                        })
                        .child(icon_svg(
                            icon,
                            15.,
                            hsla_from_rgb(if directory || selected {
                                chrome.accent
                            } else {
                                chrome.text_muted
                            }),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(entry.name.to_string_lossy().into_owned()),
                        )
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .p(px(6.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 4.))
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
    fn parent_navigation_stops_at_selected_root() {
        for root in [Path::new("docs"), Path::new("."), Path::new("../book")] {
            let child = root.join("章节");
            let nested = child.join("examples");
            assert_eq!(parent_in_root(root, &nested), Some(child.as_path()));
            assert_eq!(parent_in_root(root, &child), Some(root));
            assert_eq!(parent_in_root(root, root), None);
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
    fn scans_one_level_directories_first_and_handles_empty_and_missing_paths() {
        let root = std::env::temp_dir().join(format!(
            "mdview-folder-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("zoo")).unwrap();
        fs::create_dir(root.join("Books.md")).unwrap();
        for file in [
            "a.MD",
            "Zoo.md",
            "章节.markdown",
            "ignore.png",
            "zoo/child.md",
        ] {
            fs::write(root.join(file), []).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let entries = scan_folder(&root).unwrap();
        let names: Vec<_> = entries
            .iter()
            .map(|e| (e.name.to_string_lossy(), e.directory))
            .collect();
        assert_eq!(
            names,
            [
                ("Books.md".into(), true),
                ("zoo".into(), true),
                ("a.MD".into(), false),
                ("Zoo.md".into(), false),
                ("章节.markdown".into(), false)
            ]
        );
        assert!(scan_folder(&root.join("Books.md")).unwrap().is_empty());
        assert_eq!(scan_folder(&root.join("zoo")).unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let original = std::ffi::OsStr::from_bytes(b"notes-\xff.md");
            let subdir = root.join("Books.md");
            fs::write(subdir.join(original), []).unwrap();
            assert_eq!(scan_folder(&subdir).unwrap()[0].name, original);
        }
        fs::remove_dir_all(&root).unwrap();
        assert!(scan_folder(&root).is_err());
    }
}
