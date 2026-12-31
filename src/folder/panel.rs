//! Library queries have a separate input, scroll position and cancellation
//! scope. Closing the panel restores the tree without reconstructing it.

use gpui::{AnyWindowHandle, Entity, Subscription};
use mdview::catalog::{self, Results, TextCase};

use super::controls::{button, clipped, file_name, label, more, right_click, tip};
use super::*;
use crate::note_input::{InputEvent, NoteInput};

pub(super) struct SearchPanel {
    pub mode: Mode,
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
        let query = self.input.read(cx).text().to_owned();
        let prompt = match mode {
            Mode::Files if query.is_empty() => Some("Type part of a filename or path."),
            Mode::Text if query.is_empty() => Some(match text_case {
                TextCase::Sensitive => "Find exact, case-sensitive text in saved notes.",
                TextCase::Insensitive => "Find text in saved notes, ignoring case.",
            }),
            Mode::Backlinks
                if !active
                    .is_some_and(|path| path.starts_with(root) && tree::is_markdown(path)) =>
            {
                Some("Open a note in this folder to see its backlinks.")
            }
            _ => None,
        };
        cx.notify();
        if let Some(prompt) = prompt {
            self.message = prompt.into();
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
                        panel.message = "No matching notes.".into();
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

    fn render_modes(&self, app: &MdViewApp, cx: &mut Context<MdViewApp>) -> AnyElement {
        let theme = app.theme;
        let chrome = theme.chrome;
        let narrow = app.config.sidebar_width < 205.;
        let mut modes = div().w_full().flex().items_center().justify_between();
        for (mode, name, hint) in [
            (Mode::Files, "Name", "Filter by filename or path"),
            (Mode::Text, "Text", "Full-text search in saved notes"),
            (Mode::Tags, "Tags", "Browse and filter tags"),
            (
                Mode::Backlinks,
                if narrow { "Links" } else { "Backlinks" },
                "Notes linking to the active note",
            ),
        ] {
            modes = modes.child(
                div()
                    .id(name)
                    .role(gpui::Role::Button)
                    .aria_label(hint)
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .flex()
                    .h(px(24.))
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .px(px(if narrow { 2. } else { 5. }))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_size(px(if narrow { 10.5 } else { 11.5 }))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .when(mode == self.mode, |el| {
                        el.bg(hsla_from_rgb(chrome.accent).opacity(0.11))
                            .text_color(hsla_from_rgb(chrome.accent))
                    })
                    .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .tooltip(tip(theme, hint))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_library_search(mode, window, cx)
                    }))
                    .child(name),
            );
        }
        modes.into_any_element()
    }

    pub(super) fn caption(&self) -> Option<String> {
        self.results.as_ref().map(|results| {
            let count = results.hits.len();
            let mut text = if results.truncated {
                format!("{count}+ matches")
            } else if count == 1 {
                "1 match".into()
            } else {
                format!("{count} matches")
            };
            if results.skipped > 0 {
                text.push_str(&format!(" · {} skipped", results.skipped));
            }
            text
        })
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
                .child(self.message.clone());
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
        let compact_text =
            self.config.sidebar_width < 205. && panel.is_some_and(|panel| panel.mode == Mode::Text);
        let field = div()
            .id("library-search")
            .w_full()
            .h(px(30.))
            .flex()
            .items_center()
            .pl(px(8.))
            .gap(px(if compact_text { 3. } else { 6. }))
            .rounded(px(6.))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .bg(hsla_from_rgb(chrome.window_bg))
            .when(!compact_text, |el| {
                el.child(icon_svg(
                    Icon::Search,
                    14.,
                    hsla_from_rgb(chrome.text_muted),
                ))
            });
        let Some(panel) = panel else {
            let shortcut = self.config.keybindings.display(KeyAction::SearchLibrary);
            return field
                .role(gpui::Role::Button)
                .aria_label("Search library")
                .focusable()
                .tab_stop(true)
                .focus_visible(move |s| s.border_color(hsla_from_rgb(chrome.accent)))
                .cursor(CursorStyle::IBeam)
                .hover(move |s| s.border_color(hsla_from_rgb(chrome.accent)))
                .tooltip(tip(theme, format!("Search library ({shortcut})")))
                .on_click(cx.listener(|this, _, window, cx| this.search_library(window, cx)))
                .pr(px(8.))
                .text_size(px(12.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(label("Search library".into()))
                .when(self.config.sidebar_width >= 220., |el| {
                    el.child(
                        clipped(shortcut)
                            .max_w(gpui::relative(0.4))
                            .text_size(px(10.5)),
                    )
                })
                .into_any_element();
        };

        let font = self.settings.effective_body_font(&self.config);
        panel.input.update(cx, |input, _| {
            input.set_style(theme, font, 13., false, false)
        });
        let focus = panel.input.focus_handle(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                field
                    .pr(px(3.))
                    .cursor(CursorStyle::IBeam)
                    .border_color(hsla_from_rgb(chrome.accent))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        focus.focus(window, cx)
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .child(panel.input.clone()),
                    )
                    .when(panel.mode == Mode::Text, |el| {
                        el.child(panel.case_button(theme, cx))
                    })
                    .child(
                        button(
                            theme,
                            "close-library-search",
                            Icon::WindowClose,
                            "Return to tree (Esc)",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.close_library_search(window, cx)
                            }),
                        ),
                    ),
            )
            .child(panel.render_modes(self, cx))
            .into_any_element()
    }

    pub fn library_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.show_sidebar
            && self.active_sidebar_tab() == SidebarTab::Files
            && self
                .folder
                .as_ref()
                .and_then(|f| f.panel.as_ref())
                .is_some_and(|panel| panel.input.focus_handle(cx).is_focused(window))
    }

    pub fn start_library_search(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_menus();
        self.show_sidebar = true;
        self.sidebar_tab = SidebarTab::Files;
        let Some(folder) = &mut self.folder else {
            self.pick_library(Some((mode, window.window_handle())), cx);
            return;
        };
        folder.menu = None;
        if let Some(panel) = folder.panel.as_ref().filter(|panel| panel.mode == mode) {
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
            folder.panel = None;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }
}
