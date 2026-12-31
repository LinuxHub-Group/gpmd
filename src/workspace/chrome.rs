//! The tab strip and document controls belong to the content column. The
//! library and the native title bar stay put when switching reading modes.
use super::*;
use crate::app::folder::controls::{button, tip};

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
                    || self.workspace.busy
                    || self.loading
                    || self.modal()
                    || self.show_settings
                    || self.active_help_modal.is_some();
                editor.update(cx, |input, _| {
                    input.set_style(self.theme, font, self.config.font_size, tab.wrap, locked)
                });
            }
        }
    }

    pub(in crate::app) fn unsaved(&self) -> bool {
        self.tab().is_some_and(|t| t.dirty)
    }
    pub(in crate::app) fn writing(&self) -> bool {
        self.view_mode() != View::Preview
    }

    pub(in crate::app) fn search_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.editing = false;
        self.start_library_search(LibraryMode::Text, window, cx);
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let mut tabs = div()
            .id("document-tabs")
            .track_scroll(&self.workspace.tab_scroll)
            .overflow_x_scroll()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center();
        for (ix, tab) in self.workspace.tabs.iter().enumerate() {
            let active = Some(&tab.path) == self.current_path.as_ref();
            let name = tab
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let path = tab.path.clone();
            let closing = path.clone();
            let fg = hsla_from_rgb(if active { c.text } else { c.text_muted });
            tabs = tabs.child(
                div()
                    .id(("note-tab", ix))
                    .h_full()
                    .max_w(px(202.))
                    .px(px(9.))
                    .gap(px(7.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .bg(hsla_from_rgb(if active {
                        c.panel_bg
                    } else {
                        c.titlebar_bg
                    }))
                    .border_r_1()
                    .border_color(hsla_from_rgb(c.border_subtle))
                    .relative()
                    .when(active, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(hsla_from_rgb(c.accent)),
                        )
                    })
                    .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                    .tooltip(tip(self.theme, path.display().to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_path(path.clone(), None, window, cx)
                    }))
                    .when_else(
                        tab.dirty,
                        |el| {
                            el.child(
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(hsla_from_rgb(c.accent)),
                            )
                        },
                        |el| el.child(icon_svg(Icon::FileText, 13., fg)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(fg)
                            .child(name),
                    )
                    .child(
                        div()
                            .id("close-tab")
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(hsla_from_rgb(c.active_bg)))
                            .child(icon_svg(Icon::WindowClose, 10., fg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.request_close(closing.clone(), window, cx)
                            })),
                    ),
            );
        }
        div()
            .w_full()
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .bg(hsla_from_rgb(c.titlebar_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(c.border_subtle))
            .child(tabs)
            .child(
                div().px(px(6.)).child(
                    button(self.theme, "new-tab", Icon::Plus, "Create a note").on_click(
                        cx.listener(|this, _, window, cx| this.new_here(false, window, cx)),
                    ),
                ),
            )
            .into_any_element()
    }

    fn note_tools(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let mode = self.view_mode();
        let dirty = self.unsaved();
        let has_note = self.tab().is_some();
        let compact = width < 750.;
        let toggle = |id: &'static str, label: &'static str, icon: Icon, view: View| {
            let active = mode == view;
            let color = hsla_from_rgb(if active { c.accent } else { c.text_muted });
            div()
                .id(id)
                .h(px(26.))
                .px(px(if compact { 6. } else { 10. }))
                .gap(px(6.))
                .flex_none()
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(color)
                .when(active, |el| {
                    el.bg(hsla_from_rgb(c.active_bg))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                .tooltip(tip(self.theme, label))
                .child(icon_svg(icon, 14., color))
                .when(!compact, |el| el.child(label))
                .on_click(cx.listener(move |this, _, window, cx| this.set_view(view, window, cx)))
        };
        let tool = |id, icon, hint| button(self.theme, id, icon, hint).size(px(26.));
        let can_save = dirty && !self.workspace.busy && !self.loading;
        let save_text = if self.tab().is_some_and(|t| t.conflict && t.dirty) {
            "Save copy"
        } else {
            "Save"
        };
        let sep = || {
            div()
                .flex_none()
                .h(px(16.))
                .w(px(1.))
                .mx(px(4.))
                .bg(hsla_from_rgb(c.border_subtle))
        };
        div()
            .id("note-tools")
            .w_full()
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .overflow_x_scroll()
            .bg(hsla_from_rgb(c.panel_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(c.border_subtle))
            .child(
                tool("nav-back", Icon::Back, "Back")
                    .when(self.workspace.history.back.is_empty(), |el| {
                        el.opacity(0.35)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.travel(true, window, cx))),
            )
            .child(
                tool("nav-forward", Icon::Forward, "Forward")
                    .when(self.workspace.history.forward.is_empty(), |el| {
                        el.opacity(0.35)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.travel(false, window, cx))),
            )
            .child(sep())
            .child(
                tool(
                    "tools-shelf",
                    Icon::Shelf,
                    "Library shelf · pinned & recent",
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_shelf(window, cx))),
            )
            .when(has_note, |el| {
                el.child(
                    tool(
                        "pin-current",
                        Icon::Bookmark,
                        if self.is_pinned() {
                            "Unpin this note"
                        } else {
                            "Pin to library shelf"
                        },
                    )
                    .when(self.is_pinned(), |el| el.bg(hsla_from_rgb(c.active_bg)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pin(cx))),
                )
            })
            .child(
                tool("tools-search", Icon::Search, "Search in library")
                    .on_click(cx.listener(|this, _, window, cx| this.search_library(window, cx))),
            )
            .child(
                tool(
                    "tools-history",
                    Icon::History,
                    "Recovery · drafts, revisions and trash",
                )
                .on_click(cx.listener(|this, _, window, cx| this.show_recovery(window, cx))),
            )
            .when(has_note && self.library_root().is_some(), |el| {
                el.child(
                    tool("tools-links", Icon::Link, "Show notes linking here").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.start_library_search(LibraryMode::Backlinks, window, cx)
                        }),
                    ),
                )
            })
            .when(has_note && !self.outline.is_empty(), |el| {
                el.child(
                    tool("tools-outline", Icon::List, "Jump to heading").on_click(cx.listener(
                        |this, _, window, cx| this.present(dialogs::Dialog::Headings, window, cx),
                    )),
                )
            })
            .when(!has_note, |el| {
                el.child(sep())
                    .child(
                        tool("tools-folder", Icon::FolderOpen, "Open folder")
                            .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx))),
                    )
                    .child(tool("tools-new", Icon::Plus, "New note").on_click(
                        cx.listener(|this, _, window, cx| this.new_here(false, window, cx)),
                    ))
            })
            .child(div().flex_1().min_w(px(4.)))
            .when(has_note, |el| {
                el.when(self.writing(), |el| {
                    el.when(self.tab().is_some_and(|t| t.read_only().is_none()), |el| {
                        el.child(
                            tool("source-image", Icon::Image, "Attach an image").on_click(
                                cx.listener(|this, _, window, cx| this.pick_image(window, cx)),
                            ),
                        )
                        .child(
                            tool(
                                "source-table",
                                Icon::Table,
                                "Paste clipboard as Markdown table",
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.paste_table(window, cx)),
                            ),
                        )
                    })
                    .child(
                        tool("source-wrap", Icon::WrapText, "Wrap source lines")
                            .when(self.tab().is_some_and(|t| t.wrap), |el| {
                                el.bg(hsla_from_rgb(c.active_bg))
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(tab) = this.tab_mut() {
                                    tab.wrap = !tab.wrap;
                                }
                                cx.notify();
                            })),
                    )
                    .child(sep())
                })
                .child(toggle("preview-mode", "Read", Icon::Eye, View::Preview))
                .child(toggle("split-mode", "Split", Icon::Split, View::Split))
                .child(toggle("source-mode", "Source", Icon::Code, View::Source))
                .child(sep())
                .child(
                    div()
                        .id("save-note")
                        .flex_none()
                        .h(px(26.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla_from_rgb(if can_save {
                            c.accent
                        } else {
                            c.text_muted
                        }))
                        .when_else(
                            can_save,
                            |el| {
                                el.bg(hsla_from_rgb(c.active_bg))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.save_note(window, cx)
                                        }),
                                    )
                            },
                            |el| el.opacity(0.6),
                        )
                        .child(icon_svg(
                            Icon::Save,
                            14.,
                            hsla_from_rgb(if can_save { c.accent } else { c.text_muted }),
                        ))
                        .child(save_text),
                )
            })
            .into_any_element()
    }

    fn notice_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let tab = self.tab();
        let conflict = tab.is_some_and(|t| t.conflict);
        let recovered = tab.is_some_and(|t| t.recovered);
        let info = self
            .error_banner
            .as_deref()
            .or_else(|| tab.and_then(|t| t.backup_error.as_deref()))
            .or_else(|| {
                if conflict {
                    Some("The disk version changed. Your edits are safe in this tab.")
                } else if recovered {
                    Some("An earlier draft is available in Recovery.")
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
                .flex_none()
                .text_size(px(12.))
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
            .py(px(7.))
            .bg(hsla_from_rgb(c.active_bg))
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
                    action("recover-draft", "Recovery").on_click(
                        cx.listener(|this, _, window, cx| this.show_recovery(window, cx)),
                    ),
                )
            })
            .when(self.error_banner.is_some(), |el| {
                el.child(
                    action("hide-error", "Dismiss").on_click(cx.listener(|this, _, _, cx| {
                        this.error_banner = None;
                        cx.notify();
                    })),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_workspace(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.theme.chrome;
        self.style_source(cx);
        let width = f32::from(window.viewport_size().width)
            - if self.show_sidebar {
                self.config.sidebar_width
            } else {
                0.
            };
        let mode = self.view_mode();
        let vertical = mode == View::Split && width < 700.;
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(!self.workspace.tabs.is_empty(), |el| {
                el.child(self.tab_strip(cx))
            })
            .child(self.note_tools(width, cx))
            .child(self.notice_strip(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .when(vertical, |el| el.flex_col())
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
                    )
                    .when(mode == View::Split, |el| {
                        el.child(div().flex_none().bg(hsla_from_rgb(c.border)).when_else(
                            vertical,
                            |el| el.h(px(1.)).w_full(),
                            |el| el.w(px(1.)).h_full(),
                        ))
                    })
                    .when(mode != View::Source, |el| {
                        el.child(self.render_document_canvas(cx))
                    }),
            )
            .into_any_element()
    }
}
