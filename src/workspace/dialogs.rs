use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Intent {
    Note,
    Folder,
    Rename,
    Copy,
}

#[derive(Clone)]
pub(super) enum Dialog {
    Name {
        intent: Intent,
        path: PathBuf,
        input: Entity<NoteInput>,
    },
    Shelf,
    Headings,
    Trash(PathBuf),
    Close(PathBuf),
    Reload,
    Exit(bool),
    Recovery {
        root: PathBuf,
        records: Arc<Vec<vault::Record>>,
    },
    Disk(Entity<NoteInput>),
    Forget(vault::Record),
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl MdViewApp {
    pub(in crate::app) fn modal(&self) -> bool {
        self.workspace.dialog.is_some()
    }

    pub(super) fn present(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.busy || self.loading {
            return;
        }
        self.dismiss_menus();
        self.search.editing = false;
        match &dialog {
            Dialog::Name { input, .. } | Dialog::Disk(input) => {
                input.focus_handle(cx).focus(window, cx)
            }
            _ => self.focus_handle.focus(window, cx),
        }
        self.workspace.dialog = Some(dialog);
        cx.notify();
    }

    pub(in crate::app) fn dismiss_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.dialog = None;
        if let Some(input) = self
            .tab()
            .filter(|t| t.mode != View::Preview)
            .and_then(|t| t.input.as_ref())
        {
            input.focus_handle(cx).focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn name_dialog(
        &mut self,
        intent: Intent,
        path: PathBuf,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| NoteInput::new(initial, false, cx));
        input.update(cx, |field, cx| field.select_all(cx));
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Escape => this.dismiss_dialog(window, cx),
            InputEvent::Submit => this.submit_dialog(window, cx),
            _ => {}
        })
        .detach();
        self.present(
            Dialog::Name {
                intent,
                path,
                input,
            },
            window,
            cx,
        );
    }

    fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.workspace.dialog.clone() else {
            return;
        };
        if matches!(&dialog, Dialog::Name {input,..} if input.read(cx).text().trim().is_empty()) {
            return;
        }
        self.dismiss_dialog(window, cx);
        match dialog {
            Dialog::Name {
                intent,
                path,
                input,
            } => self.named_operation(
                intent,
                path,
                input.read(cx).text().trim().to_owned(),
                window,
                cx,
            ),
            Dialog::Trash(path) => self.trash_confirmed(path, window, cx),
            Dialog::Reload => self.reload_confirmed(window, cx),
            Dialog::Close(path) => self.close_confirmed(path, true, window, cx),
            Dialog::Exit(quit) => self.backup_and_exit(quit, window, cx),
            Dialog::Forget(record) => self.work(
                "Removing draft…",
                window,
                cx,
                move || vault::discard_recovered_draft(&record),
                |this, (), window, cx| {
                    if let Some(tab) = this.tab_mut() {
                        tab.recovered = false;
                    }
                    this.show_recovery(window, cx);
                },
            ),
            Dialog::Shelf | Dialog::Headings | Dialog::Recovery { .. } | Dialog::Disk(_) => {}
        }
    }

    pub(in crate::app) fn render_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dialog) = &self.workspace.dialog else {
            return div().into_any_element();
        };
        let c = self.theme.chrome;
        let (title,detail,submit) = match dialog {
            Dialog::Shelf=>return self.render_shelf(window,cx),
            Dialog::Headings=>("Jump to heading",format!("{} headings",self.outline.len()),""),
            Dialog::Name{intent,path,..} => {
                let (title,verb)=match intent { Intent::Note=>("New note","Create"),Intent::Folder=>("New folder","Create"),Intent::Rename=>("Rename note","Rename"),Intent::Copy=>("Save a copy","Save copy") };
                let mut detail=path.display().to_string();
                match intent {
                    Intent::Rename => detail.push_str("\nLinks to the old name will not be rewritten."),
                    Intent::Copy => detail.push_str("\nThe original and its draft will stay open."),
                    Intent::Note => detail.push_str("\nThe .md extension is added automatically."),
                    _=>{}
                }
                (title,detail,verb)
            }
            Dialog::Trash(path)=>("Move note to Trash?",format!("{} will be removed from its folder. Restore a copy from Recovery. Linked images stay in place.",path.display()),"Move to Trash"),
            Dialog::Close(path)=>("Close unsaved note?",format!("Keep your changes to {} as a local draft, or discard them. Neither option changes the original file.",file_name(path)),"Keep draft"),
            Dialog::Reload=>("Discard changes and reload?","Replace your unsaved edits with the disk version. This cannot be undone.".into(),"Discard & reload"),
            Dialog::Exit(_)=>{let count=self.workspace.tabs.iter().filter(|tab|tab.dirty).count(); ("Keep changes before closing?",format!("Unsaved notes: {count}. Keep them as local drafts in Recovery without modifying the originals, or cancel to save manually."),"Keep drafts & close")},
            Dialog::Recovery{root,records} => {
                let hint = if records.is_empty() { "No drafts, history or trashed notes here." } else { "Restore creates a new file. Originals stay unchanged." };
                ("Recovery", format!("{}\n{hint}",root.display()), "")
            },
            Dialog::Disk(_)=>("Current disk version","Read only · Your unsaved edits are still in the original tab.".to_string(),""),
            Dialog::Forget(record)=>("Permanently discard this draft?",format!("The local backup of {} and any staged images in this backup will be removed. This cannot be undone.",file_name(&record.path)),"Discard draft"),
        };
        let wide = matches!(dialog, Dialog::Recovery { .. } | Dialog::Disk(_));
        let w = if wide { 720. } else { 460. };
        let h = (f32::from(window.viewport_size().height) - 240.).clamp(100., 480.);
        let button = move |id: &'static str, name: &'static str, primary: bool| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(name)
                .flex_none()
                .h(px(30.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .when_else(
                    primary,
                    |el| {
                        el.bg(hsla_from_rgb(c.accent))
                            .text_color(hsla_from_rgb(c.window_bg))
                            .hover(|s| s.opacity(0.87))
                    },
                    |el| {
                        el.text_color(hsla_from_rgb(c.text))
                            .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                    },
                )
                .child(name)
        };
        let mut panel = div()
            .w(px(w))
            .max_w_full()
            .p(px(20.))
            .rounded(px(10.))
            .shadow(popup_shadows())
            .border_1()
            .border_color(hsla_from_rgb(c.border))
            .bg(hsla_from_rgb(c.panel_bg))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(18.))
                    .child(title),
            )
            .child(
                div()
                    .text_color(hsla_from_rgb(c.text_muted))
                    .text_size(px(13.))
                    .child(detail),
            );
        match dialog {
            Dialog::Headings => {
                panel = panel.child(
                    div()
                        .w_full()
                        .h(px(h.min(self.outline.len() as f32 * 28. + 12.)))
                        .child(self.render_outline_list(cx)),
                )
            }
            Dialog::Name { input, .. } | Dialog::Disk(input) => {
                let disk = matches!(dialog, Dialog::Disk(_));
                let font = if disk {
                    self.settings.effective_mono_font(&self.config)
                } else {
                    self.settings.effective_body_font(&self.config)
                };
                input.update(cx, |input, _| {
                    input.set_style(self.theme, font, 14., true, disk)
                });
                panel = panel.child(
                    div()
                        .w_full()
                        .h(px(if disk { h } else { 36. }))
                        .rounded(px(5.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(hsla_from_rgb(c.accent))
                        .child(input.clone()),
                );
            }
            Dialog::Recovery { root, records } if !records.is_empty() => {
                let root = root.clone();
                let count = records.len();
                let theme = self.theme;
                let records = records.clone();
                panel = panel.child(
                    uniform_list(
                        "local-recovery",
                        records.len(),
                        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|ix| {
                                    let rec = records[ix].clone();
                                    let path = rec
                                        .path
                                        .strip_prefix(&root)
                                        .unwrap_or(&rec.path)
                                        .display()
                                        .to_string();
                                    let time = rec.modified.elapsed().unwrap_or_default().as_secs();
                                    let ago = match time {
                                        0..=59 => "just now".into(),
                                        60..=3599 => format!("{} min ago", time / 60),
                                        3600..=86399 => format!("{} h ago", time / 3600),
                                        _ => format!("{} days ago", time / 86400),
                                    };
                                    let dir = root.clone();
                                    div()
                                        .id(("recovery-item", ix))
                                        .w_full()
                                        .h(px(48.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .border_b_1()
                                        .border_color(hsla_from_rgb(c.border_subtle))
                                        .child(
                                            div()
                                                .id("recovery-path")
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .tooltip(crate::app::folder::controls::tip(
                                                    theme,
                                                    path.clone(),
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .truncate()
                                                        .child(path),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .truncate()
                                                        .text_color(hsla_from_rgb(c.text_muted))
                                                        .child(format!("{} · {ago}", rec.kind)),
                                                ),
                                        )
                                        .when(rec.kind == vault::Kind::Draft, |el| {
                                            let target = rec.clone();
                                            el.child(button("forget", "Discard…", false).on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.present(
                                                        Dialog::Forget(target.clone()),
                                                        window,
                                                        cx,
                                                    )
                                                }),
                                            ))
                                        })
                                        .child(
                                            button("restore", "Restore copy", false)
                                                .text_color(hsla_from_rgb(c.accent))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.restore_record(
                                                            dir.clone(),
                                                            rec.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    },
                                                )),
                                        )
                                })
                                .collect()
                        }),
                    )
                    .w_full()
                    .h(px(h.min(count as f32 * 48.))),
                );
            }
            _ => {}
        }
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .flex_wrap()
                .gap(px(8.))
                .mt(px(4.))
                .when_some(
                    if let Dialog::Close(path) = dialog {
                        Some(path.clone())
                    } else {
                        None
                    },
                    |el, path| {
                        el.child(
                            button("close-discard", "Discard", false).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.dismiss_dialog(window, cx);
                                    this.close_confirmed(path.clone(), false, window, cx);
                                },
                            )),
                        )
                    },
                )
                .child(
                    button(
                        "cancel-dialog",
                        if submit.is_empty() { "Close" } else { "Cancel" },
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss_dialog(window, cx))),
                )
                .when(!submit.is_empty(), |el| {
                    el.child(button("confirm-dialog", submit, true).on_click(
                        cx.listener(|this, _, window, cx| this.submit_dialog(window, cx)),
                    ))
                }),
        );
        div()
            .id("note-modal")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000055))
            .p(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
            .into_any_element()
    }
}
