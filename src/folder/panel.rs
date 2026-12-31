//! Library queries have a separate input, scroll position and cancellation
//! scope. Closing the panel restores the tree without reconstructing it.

use gpui::{AnyWindowHandle, Entity, Subscription};
use mdview::catalog::{self, Results, TextCase};

use super::controls::{button, clipped, file_name, label, more, right_click, tip};
use super::*;
use crate::note_input::{InputEvent, NoteInput};

pub(super) fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Files => "Name",
        Mode::Text => "Text",
        Mode::Tags => "Tags",
        Mode::Backlinks => "Backlinks",
    }
}

impl FolderBrowser {
    pub(super) fn show_search_results(&self) -> bool {
        self.panel.as_ref().is_some_and(SearchPanel::show_results)
    }
}

pub(super) struct SearchPanel {
    pub mode: Mode,
    has_query: bool,
    show_all: Arc<AtomicBool>,
    text_case: TextCase,
    input: Entity<NoteInput>,
    _subscription: Subscription,
    scroll: UniformListScrollHandle,
    job: Option<Job>,
    results: Option<Arc<Results>>,
    message: String,
    submit: Option<AnyWindowHandle>,
    dirty: bool,
}

impl SearchPanel {
    // Tags and backlinks can be browsed without entering a filter.
    fn show_results(&self) -> bool {
        self.has_query || matches!(self.mode, Mode::Tags | Mode::Backlinks)
    }

    pub fn run(&mut self, root: &Path, active: Option<&Path>, cx: &mut Context<MdViewApp>) {
        self.job = None;
        self.results = None;
        self.submit = None;
        self.scroll = UniformListScrollHandle::new();
        self.refresh(root, active, cx);
    }

    // Saves during a long query enqueue one follow-up, not a parallel library
    // traversal. Edits to the query, on the other hand, cancel immediately.
    pub fn refresh(&mut self, root: &Path, active: Option<&Path>, cx: &mut Context<MdViewApp>) {
        if self.job.is_some() {
            self.dirty = true;
            return;
        }
        self.dirty = false;
        let mode = self.mode;
        let text_case = self.text_case;
        let show_all = self.show_all.load(Ordering::Relaxed);
        let query = self.input.read(cx).text().to_owned();
        self.has_query = !query.is_empty();
        cx.notify();
        if !self.show_results() {
            self.message.clear();
            return;
        }
        if mode == Mode::Backlinks
            && !active.is_some_and(|path| path.starts_with(root) && tree::is_markdown(path))
        {
            self.message = "Open a note in this folder to see its backlinks.".into();
            return;
        }
        let root = root.to_owned();
        let current = active.map(Path::to_owned);
        let cancel = Arc::new(AtomicBool::new(false));
        let id = cancel.clone();
        let work = cancel.clone();
        self.message = "Searching…".into();
        let task = cx.spawn(async move |this, cx| {
            let executor = cx.background_executor();
            executor.timer(Duration::from_millis(135)).await;
            let results = executor
                .spawn(async move {
                    if mode == Mode::Files {
                        return catalog::search_names(&root, &query, show_all, &work);
                    }
                    catalog::search_with_text_case(
                        &root,
                        mode,
                        &query,
                        current.as_deref(),
                        text_case,
                        &work,
                    )
                })
                .await;
            let pending = this.update(cx, |view, cx| {
                let folder = view.folder.as_mut()?;
                let panel = folder.panel.as_mut()?;
                if !panel
                    .job
                    .as_ref()
                    .is_some_and(|job| Arc::ptr_eq(&job.cancel, &id))
                {
                    return None;
                }
                panel.job = None;
                match results {
                    Ok(results) => {
                        panel.message = match mode {
                            Mode::Files => "No matching filenames or paths.",
                            Mode::Text => "No matching text in saved notes.",
                            Mode::Tags if !panel.has_query => "No tags found.",
                            Mode::Tags => "No matching tags.",
                            Mode::Backlinks if !panel.has_query => "No backlinks found.",
                            Mode::Backlinks => "No matching backlinks.",
                        }
                        .into();
                        panel.results = Some(Arc::new(results));
                    }
                    Err(error) => {
                        panel.results = None;
                        panel.message = format!("Search failed: {error}");
                    }
                }
                cx.notify();
                if panel.dirty {
                    panel.refresh(&folder.root, folder.active.as_deref(), cx);
                    return None;
                }
                Some((panel.submit.take()?, panel.first()?))
            });
            if let Ok(Some((handle, (path, line)))) = pending {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |view, cx| {
                        if view.library_input_focused(window, cx) {
                            view.open_at_line(path, line, window, cx);
                        }
                    });
                });
            }
        });
        self.job = Some(Job {
            cancel,
            _task: task,
        });
    }

    fn first(&self) -> Option<(PathBuf, usize)> {
        let hit = self.results.as_ref()?.hits.first()?;
        Some((hit.path.clone(), hit.line))
    }

    fn case_button(&self, theme: Theme, cx: &mut Context<MdViewApp>) -> impl IntoElement {
        let chrome = theme.chrome;
        let sensitive = self.text_case == TextCase::Sensitive;
        let hint = if sensitive {
            "Match case: on. Click to ignore case."
        } else {
            "Match case: off. Click to match case."
        };
        div()
            .id("library-match-case")
            .role(gpui::Role::Button)
            .aria_label("Match case")
            .aria_toggled(sensitive.into())
            .focusable()
            .tab_stop(true)
            .flex_none()
            .w(px(24.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |s| s.border_color(hsla_from_rgb(chrome.accent)))
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla_from_rgb(chrome.text_muted))
            .when(sensitive, |el| {
                el.bg(hsla_from_rgb(chrome.accent).opacity(0.11))
                    .text_color(hsla_from_rgb(chrome.accent))
            })
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .tooltip(tip(theme, hint))
            .on_click(cx.listener(|this, _, _, cx| {
                let Some(folder) = &mut this.folder else {
                    return;
                };
                let Some(panel) = folder.panel.as_mut().filter(|p| p.mode == Mode::Text) else {
                    return;
                };
                panel.text_case = match panel.text_case {
                    TextCase::Sensitive => TextCase::Insensitive,
                    TextCase::Insensitive => TextCase::Sensitive,
                };
                panel.run(&folder.root, folder.active.as_deref(), cx);
            }))
            .child("Aa")
    }

    fn mode_button(&self, theme: Theme, cx: &mut Context<MdViewApp>) -> impl IntoElement {
        let chrome = theme.chrome;
        let input = self.input.focus_handle(cx);
        let name = mode_label(self.mode);
        div()
            .id("library-search-mode")
            .role(gpui::Role::Button)
            .aria_label(format!("Search by {name}"))
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.bg(hsla_from_rgb(chrome.active_bg)))
            .flex_none()
            .max_w(gpui::relative(0.54))
            .flex()
            .items_center()
            .h(px(22.))
            .px(px(3.))
            .gap(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla_from_rgb(chrome.text))
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.show_search_modes(event.position(), input.clone(), window, cx);
                }),
            )
            .child(clipped(name.into()))
            .child(icon_svg(
                Icon::ChevronDown,
                11.,
                hsla_from_rgb(chrome.text_muted),
            ))
    }

    pub(super) fn caption(&self, compact: bool) -> Option<(String, String)> {
        let results = self.results.as_ref().filter(|r| !r.hits.is_empty())?;
        let count = results.hits.len();
        let number = if results.truncated {
            format!("{count}+")
        } else {
            count.to_string()
        };
        let matches = if count == 1 {
            "1 match".into()
        } else {
            format!("{number} matches")
        };
        let mut detail = matches.clone();
        if results.skipped > 0 {
            detail.push_str(&format!(" · {} skipped", results.skipped));
        }
        let label = if compact { number } else { matches };
        Some((label, detail))
    }

    pub fn render_results(
        &self,
        folder: &FolderBrowser,
        theme: Theme,
        target_line: Option<usize>,
        cx: &mut Context<MdViewApp>,
    ) -> (AnyElement, Option<&UniformListScrollHandle>) {
        let chrome = theme.chrome;
        let Some(results) = self.results.clone().filter(|r| !r.hits.is_empty()) else {
            let message = div()
                .p(px(12.))
                .text_size(px(12.))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(self.message.clone())
                .when_some(self.results.as_ref().filter(|r| r.skipped > 0), |el, r| {
                    el.child(div().child(format!("{} skipped", r.skipped)))
                });
            return (message.into_any_element(), None);
        };
        let app = cx.weak_entity();
        let root = folder.root.clone();
        let active = folder.active.clone();
        let show_excerpt = self.mode != Mode::Files;
        let list = uniform_list("library-hits", results.hits.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let hit = &results.hits[ix];
                    let relative = hit.path.strip_prefix(&root).unwrap_or(&hit.path);
                    let title = file_name(&hit.path);
                    let directory = relative.parent().filter(|dir| !dir.as_os_str().is_empty());
                    let line = hit.line;
                    let path = hit.path.clone();
                    let selected = active.as_deref().is_some_and(|p| same_path(p, &path))
                        && (!show_excerpt || target_line == Some(line));
                    let detail = hit.snippet.clone();
                    let full = if line == 0 {
                        relative.display().to_string()
                    } else {
                        format!("{}:{line}\n{detail}", relative.display())
                    };
                    let more = more(theme, &app, &path, false, selected);
                    let right_click = right_click(&app, &path, false);
                    let app = app.clone();
                    controls::library_row(theme, selected)
                        .id(("library-hit", ix))
                        .h(px(if show_excerpt { 50. } else { 32. }))
                        .pl(px(7.))
                        .on_mouse_down(MouseButton::Right, right_click)
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |view, cx| {
                                view.open_at_line(path.clone(), line, window, cx)
                            });
                        })
                        .child(
                            div()
                                .id("library-hit-content")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .tooltip(tip(theme, full))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_size(px(13.))
                                        .child(label(title).font_weight(FontWeight::SEMIBOLD))
                                        .when_some(directory, |el, dir| {
                                            el.child(
                                                clipped(file_name(dir))
                                                    .max_w(gpui::relative(0.32))
                                                    .text_size(px(11.))
                                                    .text_color(hsla_from_rgb(chrome.text_muted)),
                                            )
                                        })
                                        .when(line > 0, |el| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(11.))
                                                    .text_color(hsla_from_rgb(chrome.accent))
                                                    .child(format!("L{line}")),
                                            )
                                        }),
                                )
                                .when(show_excerpt, |el| {
                                    el.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .text_size(px(12.))
                                            .text_color(hsla_from_rgb(chrome.text_muted))
                                            .child(label(detail)),
                                    )
                                }),
                        )
                        .child(more)
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .p(px(5.))
        .pr(px(SCROLLBAR_TRACK_SIZE + 2.))
        .track_scroll(&self.scroll);
        (list.into_any_element(), Some(&self.scroll))
    }
}

impl MdViewApp {
    pub(super) fn render_library_search(
        &self,
        panel: Option<&SearchPanel>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let chrome = theme.chrome;
        let Some(panel) = panel else {
            return div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .pl(px(5.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_from_rgb(chrome.text))
                .child("Files")
                .child(
                    button(theme, "search-files", Icon::Search, "Search files").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.start_library_search(Mode::Files, window, cx)
                        }),
                    ),
                )
                .into_any_element();
        };
        let field = div()
            .id("library-search")
            .w_full()
            .h(px(30.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .bg(hsla_from_rgb(chrome.window_bg));

        let font = self.settings.effective_body_font(&self.config);
        panel.input.update(cx, |input, _| {
            input.set_style(theme, font, 13., false, false)
        });
        field
            .px(px(3.))
            .gap(px(2.))
            .border_color(hsla_from_rgb(chrome.accent))
            .on_action(cx.listener(|this, _: &CloseDrawer, window, cx| {
                this.close_library_search(window, cx)
            }))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .child(panel.input.clone()),
            )
            .child(panel.mode_button(theme, cx))
            .when(panel.mode == Mode::Text, |el| {
                el.child(panel.case_button(theme, cx))
            })
            .child(
                button(
                    theme,
                    "close-library-search",
                    Icon::WindowClose,
                    "Close search (Esc)",
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_library_search(window, cx))),
            )
            .into_any_element()
    }

    pub fn library_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.show_sidebar
            && self
                .folder
                .as_ref()
                .and_then(|f| f.panel.as_ref())
                .is_some_and(|panel| panel.input.focus_handle(cx).is_focused(window))
    }

    // Switching the filter in place should not discard a query already typed.
    pub(super) fn change_library_mode(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = &mut self.folder else {
            return;
        };
        let Some(panel) = &mut folder.panel else {
            return;
        };
        panel.input.focus_handle(cx).focus(window, cx);
        if panel.mode != mode {
            panel.mode = mode;
            panel.run(&folder.root, folder.active.as_deref(), cx);
        }
    }

    pub fn start_library_search(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_menus();
        self.search.editing = false;
        self.show_sidebar = true;
        let Some(folder) = &mut self.folder else {
            self.pick_library(Some((mode, window.window_handle())), cx);
            return;
        };
        folder.menu = None;
        if let Some(panel) = &mut folder.panel {
            if panel.mode != mode {
                panel.mode = mode;
                panel.run(&folder.root, folder.active.as_deref(), cx);
            }
            panel.input.focus_handle(cx).focus(window, cx);
            panel.input.update(cx, |input, cx| input.select_all(cx));
            cx.notify();
            return;
        }
        let input = cx.new(|cx| NoteInput::new(String::new(), false, cx));
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                let Some(folder) = &mut this.folder else {
                    return;
                };
                let Some(panel) = &mut folder.panel else {
                    return;
                };
                match event {
                    InputEvent::Changed => panel.run(&folder.root, folder.active.as_deref(), cx),
                    InputEvent::Submit if panel.job.is_some() => {
                        panel.submit = Some(window.window_handle())
                    }
                    InputEvent::Submit => {
                        if let Some((path, line)) = panel.first() {
                            this.open_at_line(path, line, window, cx);
                        }
                    }
                    InputEvent::Escape => this.close_library_search(window, cx),
                    _ => {}
                }
            });
        input.focus_handle(cx).focus(window, cx);
        let mut panel = SearchPanel {
            mode,
            has_query: false,
            show_all: folder.show_all.clone(),
            text_case: folder
                .panel
                .as_ref()
                .map(|p| p.text_case)
                .unwrap_or_default(),
            input,
            _subscription: subscription,
            scroll: UniformListScrollHandle::new(),
            job: None,
            results: None,
            message: String::new(),
            submit: None,
            dirty: false,
        };
        panel.run(&folder.root, folder.active.as_deref(), cx);
        folder.panel = Some(panel);
    }

    fn close_library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = &mut self.folder {
            folder.menu = None;
            folder.panel = None;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }
}
