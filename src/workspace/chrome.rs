//! Reading and editing share one document bar. Global commands live in the
//! title bar and the File / View menus, not in a second row of note tools.
use super::*;
use crate::app::folder::controls::{button, segment, tip};

// Align with one loose note in the sidebar: 30px row + 2 × 5px padding + rule.
pub(super) const BAR_HEIGHT: f32 = 41.;
const LABELED_MODES_WIDTH: f32 = 600.;
const MIN_TAB_WIDTH: f32 = 104.;
const TAB_GAP: f32 = 5.;
// Reserve room for the file switcher as well as the compact modes.
const THREE_MODES_WIDTH: f32 = MIN_TAB_WIDTH + 117. + 31.;

impl MdViewApp {
    pub(in crate::app) fn source_focused(&self, window: &Window, cx: &App) -> bool {
        self.tab()
            .filter(|t| t.mode != View::Preview)
            .and_then(|t| t.input.as_ref())
            .is_some_and(|i| i.focus_handle(cx).is_focused(window))
    }

    pub(in crate::app) fn style_source(&self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab() {
            if let Some(editor) = &tab.input {
                let font = self.settings.effective_mono_font(&self.config);
                let locked = tab.read_only().is_some()
                    || (self.workspace.busy && self.workspace.saving.is_none())
                    || self.loading
                    || self.modal()
                    || self.show_settings
                    || self.active_help_modal.is_some();
                editor.update(cx, |input, _| {
                    input.set_style(self.theme, font, self.config.font_size, tab.wrap, locked);
                    input.set_line_numbers(self.config.source_line_numbers);
                });
            }
        }
    }

    pub(in crate::app) fn unsaved(&self) -> bool {
        self.tab().is_some_and(|t| t.dirty)
    }
    pub(in crate::app) fn source_stats(&self, cx: &App) -> Option<(usize, usize)> {
        let tab = self.tab().filter(|t| t.mode == View::Source)?;
        let input = tab.input.as_ref()?.read(cx);
        Some((input.line_count(), input.text().len()))
    }

    pub(in crate::app) fn writing(&self) -> bool {
        self.view_mode() != View::Preview
    }

    pub(in crate::app) fn search_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.editing = false;
        self.start_library_search(LibraryMode::Text, window, cx);
    }

    pub(in crate::app) fn show_headings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.preview_stale {
            self.refresh_preview(drafts::PreviewDemand::Headings, window, cx);
        } else if !self.outline.is_empty() {
            self.present(dialogs::Dialog::Headings, window, cx);
        } else {
            self.set_transient_notice("No headings in this note", cx);
        }
    }

    pub(in crate::app) fn show_backlinks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.editing = false;
        self.start_library_search(LibraryMode::Backlinks, window, cx);
    }

    pub(in crate::app) fn home_visible(&self) -> bool {
        self.current_path.is_none() && self.document.blocks.is_empty()
    }

    fn tabs(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        // Re-reveal on window/sidebar resize only. Doing so on every paint would
        // fight horizontal wheel scrolling when browsing background tabs.
        let resized = self.workspace.last_bar_width.replace(width) != width;
        let mut tabs = div()
            .id("document-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Open notes")
            .track_scroll(&self.workspace.tab_scroll)
            .overflow_x_scroll()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                let scroll = &this.workspace.tab_scroll;
                let delta = ev.delta.pixel_delta(px(BAR_HEIGHT));
                if delta.x == px(0.) && scroll.max_offset().x > px(0.) {
                    scroll.set_offset(point(
                        (scroll.offset().x + delta.y).clamp(-scroll.max_offset().x, px(0.)),
                        px(0.),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for (ix, tab) in self.workspace.tabs.iter().enumerate() {
            let active = Some(&tab.path) == self.current_path.as_ref();
            if resized && active {
                self.workspace.tab_scroll.scroll_to_item(ix);
            }
            let path = tab.path.clone();
            let closing = path.clone();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let next_active = self
                .workspace
                .tabs
                .get(ix + 1)
                .is_some_and(|next| Some(&next.path) == self.current_path.as_ref());
            let inset = if active || next_active { 0. } else { 12. };
            let fg = hsla_from_rgb(if active { c.text } else { c.text_muted });
            let group = "note-tab";
            tabs = tabs.child(
                div()
                    .id(("note-tab", ix))
                    .group(group)
                    .role(gpui::Role::Tab)
                    .aria_label(name.clone())
                    .aria_selected(active)
                    .relative()
                    .min_w(px(MIN_TAB_WIDTH))
                    .max_w(gpui::relative(1.))
                    .h_full()
                    .pl(px(15.))
                    .pr(px(8.))
                    .gap(px(TAB_GAP))
                    .flex_none()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .when_else(
                        active,
                        |el| {
                            el.bg(hsla_from_rgb(c.window_bg)).child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(2.))
                                    .bg(hsla_from_rgb(c.accent)),
                            )
                        },
                        |el| {
                            el.hover(move |s| s.bg(hsla_from_rgb(c.hover_bg))).child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(1.))
                                    .bg(hsla_from_rgb(c.border_subtle)),
                            )
                        },
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top(px(inset))
                            .bottom(px(inset))
                            .w(px(1.))
                            .bg(hsla_from_rgb(c.border_subtle)),
                    )
                    .tooltip(tip(self.theme, path.display().to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if active {
                            this.set_view(this.view_mode(), window, cx);
                        } else {
                            this.open_path(path.clone(), None, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(158.))
                            // Never slide Close under the pointer when a save completes.
                            .when(!tab.dirty, |el| {
                                el.mr(px(folder::controls::SAVE_MARK_SIZE + TAB_GAP))
                            })
                            .flex_grow(1.)
                            .truncate()
                            .child(name),
                    )
                    .when(tab.dirty, |el| {
                        el.child(folder::controls::save_mark(
                            self.theme,
                            &cx.weak_entity(),
                            tab.path.clone(),
                        ))
                    })
                    .child(
                        div()
                            .id("close-tab")
                            .role(gpui::Role::Button)
                            .aria_label("Close file")
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!active, |el| {
                                el.opacity(0.).group_hover(group, |s| s.opacity(1.))
                            })
                            .hover(move |s| s.bg(hsla_from_rgb(c.border_subtle)))
                            .child(icon_svg(
                                Icon::WindowClose,
                                10.,
                                hsla_from_rgb(c.text_muted),
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.request_close(closing.clone(), window, cx)
                            })),
                    ),
            );
        }
        if self.workspace.tabs.len() < 2 {
            return tabs.into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .child(tabs)
            .child(
                button(self.theme, "open-files", Icon::ChevronDown, "Switch files")
                    .size(px(28.))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                        this.open_switcher(event.position().x, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn view_switch(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let compact = width < LABELED_MODES_WIDTH;
        if width < THREE_MODES_WIDTH {
            let (icon, hint) = match self.view_mode() {
                View::Preview => (Icon::Eye, "Read · Switch to Split"),
                View::Split => (Icon::Split, "Split · Switch to Source"),
                View::Source => (Icon::Code, "Source · Switch to Read"),
            };
            return button(self.theme, "cycle-mode", icon, hint)
                .size(px(28.))
                .on_click(cx.listener(|this, _, window, cx| this.cycle_view(window, cx)))
                .into_any_element();
        }
        let mut modes = div()
            .flex_none()
            .flex()
            .items_center()
            .ml(px(4.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(hsla_from_rgb(c.hover_bg));
        for (id, label, icon, mode) in [
            ("preview-mode", "Read", Icon::Eye, View::Preview),
            ("split-mode", "Split", Icon::Split, View::Split),
            ("source-mode", "Source", Icon::Code, View::Source),
        ] {
            let active = mode == self.view_mode();
            let hint = format!(
                "{label} · Cycle views: {}",
                self.config.keybindings.display(KeyAction::CycleView)
            );
            modes = modes.child(
                segment(self.theme, id, icon, label, active, compact)
                    .px(px(if compact { 8. } else { 10. }))
                    .flex_none()
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| s.border_color(hsla_from_rgb(c.accent)))
                    .tooltip(tip(self.theme, hint))
                    .when(!active, |el| {
                        el.hover(move |s| s.bg(hsla_from_rgb(c.active_bg)))
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.set_view(mode, window, cx)),
                    ),
            );
        }
        modes.into_any_element()
    }

    fn document_bar(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let tab = self.tab();
        let pinned = self.is_pinned();
        let tool = |id, icon, hint| button(self.theme, id, icon, hint).size(px(28.));
        let mut bar = div()
            .w_full()
            .h(px(BAR_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .relative()
            .pr(px(10.))
            .gap(px(3.))
            .bg(hsla_from_rgb(c.titlebar_bg))
            // Draw behind the tabs: the current tab opens directly onto the page.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(hsla_from_rgb(c.border_subtle)),
            );
        if self.current_path.is_none() {
            bar = bar
                .when(!self.workspace.tabs.is_empty(), |el| {
                    el.child(self.tabs(width, cx))
                })
                .child(
                    div()
                        .when(self.workspace.tabs.is_empty(), |el| el.flex_1())
                        .pl(px(14.))
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Welcome guide"),
                )
                .child(
                    tool("close-document", Icon::WindowClose, "Close").on_click(
                        cx.listener(|this, _, window, cx| this.close_current(window, cx)),
                    ),
                );
            return bar.into_any_element();
        }
        bar = bar.child(self.tabs(width, cx));
        if tab.is_some() && width >= 480. {
            bar = bar.child(
                tool(
                    "pin-current",
                    Icon::Bookmark,
                    if pinned {
                        "Unpin from shelf"
                    } else {
                        "Pin to shelf"
                    },
                )
                .when(pinned, |el| el.bg(hsla_from_rgb(c.accent).opacity(0.12)))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_pin(cx))),
            );
        }
        if width >= 390. && (!self.outline.is_empty() || self.workspace.preview_stale) {
            bar = bar.child(
                tool("tools-outline", Icon::List, "Jump to heading")
                    .on_click(cx.listener(|this, _, window, cx| this.show_headings(window, cx))),
            );
        }
        if tab.is_some_and(|t| t.retained_bytes() <= MAX_EDITOR_BYTES) {
            bar = bar.child(self.view_switch(width, cx));
        }
        bar.into_any_element()
    }

    /// Editing commands occupy the existing status line, not another toolbar.
    pub(in crate::app) fn editing_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let Some(tab) = self.tab() else {
            return div().into_any_element();
        };
        div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(3.))
            .when(tab.read_only().is_none(), |el| {
                el.child(
                    button(
                        self.theme,
                        "source-image",
                        Icon::Image,
                        "Attach an image or PDF",
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.pick_attachment(window, cx))),
                )
                .child(
                    button(
                        self.theme,
                        "source-table",
                        Icon::Table,
                        "Paste clipboard as a Markdown table",
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.paste_table(window, cx))),
                )
            })
            .child(
                button(
                    self.theme,
                    "source-wrap",
                    Icon::WrapText,
                    "Wrap source lines",
                )
                .when(tab.wrap, |el| el.bg(hsla_from_rgb(c.active_bg)))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(tab) = this.tab_mut() {
                        tab.wrap = !tab.wrap;
                    }
                    cx.notify();
                })),
            )
            .child(
                div()
                    .ml(px(5.))
                    .h(px(14.))
                    .w(px(1.))
                    .bg(hsla_from_rgb(c.border_subtle)),
            )
            .into_any_element()
    }

    fn notice_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let tab = self.tab();
        // Global errors may concern a different tab (e.g. a background save).
        // Never place actions targeting the current note next to that message.
        let conflict = self.error_banner.is_none() && tab.is_some_and(|t| t.conflict);
        let recovered = self.error_banner.is_none() && tab.is_some_and(Tab::show_draft_notice);
        let info = self
            .error_banner
            .as_deref()
            .or_else(|| tab.and_then(|t| t.backup_error.as_deref()))
            .or_else(|| {
                if conflict {
                    Some(if tab.is_some_and(|t| t.dirty) {
                        "The file changed on disk. Your draft is still open."
                    } else {
                        "The file changed or is unavailable. This tab still shows the last version."
                    })
                } else if recovered {
                    Some("An earlier draft is available.")
                } else {
                    tab.and_then(Tab::read_only)
                }
            });
        let Some(message) = info else {
            return div().into_any_element();
        };
        let action = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(text)
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.underline())
                .flex_none()
                .text_size(px(12.5))
                .cursor_pointer()
                .text_color(hsla_from_rgb(c.accent))
                .hover(|s| s.underline())
                .child(text)
        };
        div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(12.))
            .px(px(14.))
            .py(px(8.))
            .bg(hsla_from_rgb(c.accent).opacity(0.08))
            .text_size(px(12.5))
            .child(div().flex_1().min_w(px(100.)).child(message.to_owned()))
            .when(conflict, |el| {
                el.child(
                    action("compare-disk", "View disk")
                        .on_click(cx.listener(|this, _, window, cx| this.view_disk(window, cx))),
                )
                .child(
                    action("reload-disk", "Reload…").on_click(
                        cx.listener(|this, _, window, cx| this.request_reload(window, cx)),
                    ),
                )
                .child(
                    action("save-conflict", "Save copy…")
                        .on_click(cx.listener(|this, _, window, cx| this.save_copy(window, cx))),
                )
            })
            .when(recovered, |el| {
                el.child(
                    action("recover-draft", "Open recovery").on_click(
                        cx.listener(|this, _, window, cx| this.show_recovery(window, cx)),
                    ),
                )
                .child(
                    action("dismiss-draft-notice", "Dismiss")
                        .tooltip(tip(
                            self.theme,
                            "Hide this reminder without deleting the draft",
                        ))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(tab) = this.tab_mut() {
                                tab.draft_notice_dismissed = true;
                                this.restore_workspace_focus(window, cx);
                                cx.notify();
                            }
                        })),
                )
            })
            .when(self.error_banner.is_some(), |el| {
                el.child(
                    action("hide-error", "Dismiss").on_click(cx.listener(|this, _, window, cx| {
                        this.error_banner = None;
                        this.restore_workspace_focus(window, cx);
                        cx.notify();
                    })),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_workspace(
        &self,
        window: &Window,
        compact_reader: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.theme.chrome;
        self.style_source(cx);
        let width = f32::from(window.viewport_size().width)
            - if self.show_sidebar {
                self.config.sidebar_width + SIDEBAR_DIVIDER_WIDTH
            } else {
                0.
            };
        let mode = self.view_mode();
        let vertical = mode == View::Split && width < 700.;
        let column = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden();
        if self.home_visible() {
            return column
                .when(!self.workspace.tabs.is_empty(), |el| {
                    el.child(
                        div()
                            .w_full()
                            .h(px(BAR_HEIGHT))
                            .flex_none()
                            .flex()
                            .bg(hsla_from_rgb(c.titlebar_bg))
                            .child(self.tabs(width, cx)),
                    )
                })
                .child(self.notice_strip(cx))
                .child(self.render_home(window, cx))
                .into_any_element();
        }
        column
            .when(!compact_reader, |el| el.child(self.document_bar(width, cx)))
            .child(self.notice_strip(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when(vertical, |el| el.flex_col())
                    .when(mode != View::Source, |el| {
                        el.child(self.render_document_canvas(window, cx))
                    })
                    .when(mode == View::Split, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .bg(hsla_from_rgb(c.border_subtle))
                                .when_else(
                                    vertical,
                                    |el| el.h(px(1.)).w_full(),
                                    |el| el.w(px(1.)).h_full(),
                                ),
                        )
                    })
                    .when_some(
                        self.tab()
                            .filter(|tab| tab.mode != View::Preview)
                            .and_then(|tab| tab.input.clone()),
                        |el, editor| {
                            el.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .when_else(vertical, |el| el.w_full(), |el| el.h_full())
                                    .overflow_hidden()
                                    .child(editor),
                            )
                        },
                    ),
            )
            .into_any_element()
    }
}
