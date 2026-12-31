//! Reading and editing share one document bar. Global commands live in the
//! title bar and the File / View menus, not in a second row of note tools.
use super::*;
use crate::app::folder::controls::{button, segment, tip};

pub(in crate::app) const BAR_HEIGHT: f32 = 46.;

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

    pub(in crate::app) fn show_headings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.outline.is_empty() {
            self.present(dialogs::Dialog::Headings, window, cx);
        }
    }

    pub(in crate::app) fn show_backlinks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.editing = false;
        self.start_library_search(LibraryMode::Backlinks, window, cx);
    }

    pub(in crate::app) fn home_visible(&self) -> bool {
        self.current_path.is_none() && self.document.blocks.is_empty()
    }

    fn tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let mut tabs = div()
            .id("document-tabs")
            .track_scroll(&self.workspace.tab_scroll)
            .overflow_x_scroll()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .gap(px(3.))
            .items_center()
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                let scroll = &this.workspace.tab_scroll;
                let delta = ev.delta.pixel_delta(px(46.));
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
            let path = tab.path.clone();
            let closing = path.clone();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let fg = hsla_from_rgb(if active { c.text } else { c.text_muted });
            let accent = hsla_from_rgb(c.accent);
            let group = "note-tab";
            tabs = tabs.child(
                div()
                    .id(("note-tab", ix))
                    .group(group)
                    .max_w(px(204.))
                    .h(px(30.))
                    .pl(px(9.))
                    .pr(px(5.))
                    .gap(px(7.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(fg)
                    .when_else(
                        active,
                        |el| el.bg(accent.opacity(0.1)).font_weight(FontWeight::SEMIBOLD),
                        |el| el.hover(move |s| s.bg(hsla_from_rgb(c.hover_bg))),
                    )
                    .tooltip(tip(self.theme, path.display().to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if active {
                            this.set_view(this.view_mode(), window, cx);
                        } else {
                            this.open_path(path.clone(), None, window, cx);
                        }
                    }))
                    .when_else(
                        tab.dirty,
                        |el| el.child(div().size(px(7.)).rounded_full().bg(accent)),
                        |el| {
                            el.child(icon_svg(
                                Icon::FileText,
                                14.,
                                if active { accent } else { fg },
                            ))
                        },
                    )
                    .child(div().min_w_0().truncate().child(name))
                    .child(
                        div()
                            .id("close-tab")
                            .role(gpui::Role::Button)
                            .aria_label("Close note")
                            .size(px(18.))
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
        tabs.into_any_element()
    }

    fn view_switch(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = self.theme.chrome;
        let mut modes = div().flex_none().flex().items_center().gap(px(3.));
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
                    .px(px(if compact { 6. } else { 9. }))
                    .flex_none()
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| s.border_color(hsla_from_rgb(c.accent)))
                    .tooltip(tip(self.theme, hint))
                    .when(!active, |el| {
                        el.hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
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
        let compact = width
            < if self.workspace.tabs.len() > 1 {
                700.
            } else {
                555.
            };
        let pinned = self.is_pinned();
        let tool = |id, icon, hint| button(self.theme, id, icon, hint).size(px(28.));
        let mut bar = div()
            .w_full()
            .h(px(BAR_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .px(px(10.))
            .gap(px(4.))
            .bg(hsla_from_rgb(c.titlebar_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(c.border_subtle));
        if width >= 420.
            && (!self.workspace.history.back.is_empty()
                || !self.workspace.history.forward.is_empty())
        {
            for (back, id, icon, hint) in [
                (true, "nav-back", Icon::Back, "Back"),
                (false, "nav-forward", Icon::Forward, "Forward"),
            ] {
                let enabled = if back {
                    !self.workspace.history.back.is_empty()
                } else {
                    !self.workspace.history.forward.is_empty()
                };
                bar = bar.child(tool(id, icon, hint).when_else(
                    enabled,
                    |el| {
                        el.on_click(
                            cx.listener(move |this, _, window, cx| this.travel(back, window, cx)),
                        )
                    },
                    |el| el.opacity(0.35).cursor_default(),
                ));
            }
        }
        if tab.is_none() {
            let title = self
                .current_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Welcome guide".into());
            bar = bar
                .when(!self.workspace.tabs.is_empty(), |el| {
                    el.child(self.tabs(cx))
                })
                .child(
                    div()
                        .when(self.workspace.tabs.is_empty(), |el| el.flex_1())
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    tool("close-document", Icon::WindowClose, "Close").on_click(
                        cx.listener(|this, _, window, cx| this.close_current(window, cx)),
                    ),
                );
            return bar.into_any_element();
        }
        bar = bar.child(self.tabs(cx));
        if width >= 480. {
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
        if width >= 620.
            && self.outline.len() >= 3
            && !(self.show_sidebar && self.active_sidebar_tab() == SidebarTab::Outline)
        {
            bar = bar.child(
                tool("tools-outline", Icon::List, "Jump to heading")
                    .on_click(cx.listener(|this, _, window, cx| this.show_headings(window, cx))),
            );
        }
        if tab.is_some_and(|t| t.base.text.len() <= MAX_EDITOR_BYTES) {
            bar = bar.child(self.view_switch(compact, cx));
        }
        // The conflict banner owns Save copy. Don't offer the same action twice.
        if tab.is_some_and(|t| t.dirty && !t.conflict) {
            let color = hsla_from_rgb(c.window_bg);
            bar = bar.child(
                div()
                    .id("save-note")
                    .role(gpui::Role::Button)
                    .aria_label("Save note")
                    .ml(px(3.))
                    .h(px(30.))
                    .px(px(if compact { 8. } else { 12. }))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .bg(hsla_from_rgb(c.accent))
                    .tooltip(tip(
                        self.theme,
                        format!(
                            "Save · {}",
                            self.config.keybindings.display(KeyAction::SaveNote)
                        ),
                    ))
                    .when_else(
                        !self.workspace.busy && !self.loading,
                        |el| {
                            el.cursor_pointer().hover(|s| s.opacity(0.87)).on_click(
                                cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                            )
                        },
                        |el| el.opacity(0.6),
                    )
                    .child(icon_svg(Icon::Save, 14., color))
                    .when(!compact, |el| el.child("Save")),
            );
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
                    button(self.theme, "source-image", Icon::Image, "Attach an image")
                        .on_click(cx.listener(|this, _, window, cx| this.pick_image(window, cx))),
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
        let conflict = tab.is_some_and(|t| t.conflict);
        let recovered = tab.is_some_and(|t| t.recovered);
        let info = self
            .error_banner
            .as_deref()
            .or_else(|| tab.and_then(|t| t.backup_error.as_deref()))
            .or_else(|| {
                if conflict {
                    Some("The file changed on disk. Your draft is still open.")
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
        compact_reader: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.theme.chrome;
        self.style_source(cx);
        let width = f32::from(window.viewport_size().width)
            - if self.show_sidebar {
                self.config.sidebar_width + SIDEBAR_RESIZE_HANDLE_WIDTH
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
                            .child(self.tabs(cx)),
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
                    .when(mode != View::Source, |el| {
                        el.child(self.render_document_canvas(cx))
                    }),
            )
            .into_any_element()
    }
}
