//! Commands that can change the filesystem or the set of open documents.
use super::dialogs::{Dialog, Intent};
use super::drafts::Write;
use super::*;

impl MdViewApp {
    /// Serialize explicit writes in a window. Guard navigation and window
    /// close until completion. Only a snapshot save allows continued typing.
    pub(super) fn work<R: Send + 'static>(
        &mut self,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> io::Result<R> + Send + 'static,
        finish: impl FnOnce(&mut Self, R, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.workspace.busy || self.loading {
            return;
        }
        self.workspace.busy = true;
        self.workspace.epoch = self.workspace.epoch.wrapping_add(1);
        self.style_source(cx);
        self.dismiss_menus();
        self.error_banner = None;
        self._notice_task = None;
        self.status_notice = Some(label.to_owned());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.workspace.busy = false;
                view.workspace.epoch = view.workspace.epoch.wrapping_add(1);
                view.style_source(cx);
                view.status_notice = None;
                match result {
                    Ok(result) => finish(view, result, window, cx),
                    Err(err) => view.error_banner = Some(err.to_string()),
                }
                view.flush_recheck(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn active_dir(&self) -> Option<PathBuf> {
        let parent = self.current_path.as_ref().and_then(|p| p.parent());
        match self.library_root() {
            Some(root) => Some(
                parent
                    .filter(|p| p.starts_with(root))
                    .unwrap_or(root)
                    .to_owned(),
            ),
            None => parent.map(Path::to_owned),
        }
    }

    pub(in crate::app) fn open_shelf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.present(Dialog::Shelf, window, cx);
    }

    pub(super) fn pick_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.tab().and_then(|t| t.input.clone()) else {
            return;
        };
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Attach an image or PDF".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = dialog.await {
                let _ = this.update_in(cx, |view, window, cx| {
                    if view.tab().and_then(|t| t.input.as_ref()) == Some(&target) {
                        view.stage_attachment(None, paths.into_iter().next(), window, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn new_here(
        &mut self,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dir) = self.active_dir() {
            self.request_new(dir, folder, window, cx);
        } else {
            self.dismiss_menus();
            let picker = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Choose a notes folder".into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(paths))) = picker.await {
                    if let Some(root) = paths.into_iter().next() {
                        let _ = this.update_in(cx, |view, window, cx| {
                            view.open_folder(root.clone(), cx);
                            view.request_new(root, folder, window, cx);
                        });
                    }
                }
            })
            .detach();
        }
    }

    pub(in crate::app) fn request_new(
        &mut self,
        dir: PathBuf,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let intent = if folder { Intent::Folder } else { Intent::Note };
        self.name_dialog(intent, dir, String::new(), window, cx);
    }

    pub(in crate::app) fn request_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_path.as_ref() != Some(&path) {
            self.navigate(path, Navigation::Rename, window, cx);
            return;
        }
        if !self.clean_for_mutation(cx) {
            return;
        }
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.name_dialog(Intent::Rename, path, name, window, cx);
    }

    pub(in crate::app) fn request_trash(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_path.as_ref() != Some(&path) {
            self.navigate(path, Navigation::Trash, window, cx);
            return;
        }
        if self.clean_for_mutation(cx) {
            self.present(Dialog::Trash(path), window, cx);
        }
    }

    fn clean_for_mutation(&mut self, cx: &mut Context<Self>) -> bool {
        self.dismiss_menus();
        let Some(tab) = self.tab() else { return false };
        let reason = if tab.dirty || tab.conflict {
            Some("Save or resolve your draft before renaming or moving this note.")
        } else {
            tab.read_only()
        };
        if let Some(reason) = reason {
            self.error_banner = Some(reason.to_owned());
            cx.notify();
            return false;
        }
        true
    }

    pub(super) fn save_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path.clone() {
            let name = format!(
                "{} copy",
                path.file_stem().unwrap_or_default().to_string_lossy()
            );
            self.name_dialog(Intent::Copy, path, name, window, cx);
        }
    }

    pub(super) fn named_operation(
        &mut self,
        intent: Intent,
        path: PathBuf,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = (match intent {
            Intent::Rename | Intent::Copy => path.parent().map(Path::to_owned),
            _ => Some(path.clone()),
        }) else {
            return;
        };
        let root = self
            .library_root()
            .filter(|root| dir.starts_with(root))
            .unwrap_or(&dir)
            .to_owned();
        if intent != Intent::Folder {
            let name = match vault::note_name(&title) {
                Ok(name) => name,
                Err(err) => {
                    self.error_banner = Some(err.to_string());
                    cx.notify();
                    return;
                }
            };
            let destination = dir.join(name);
            if self.workspace.tabs.iter().any(|t| {
                t.path == destination
                    || (cfg!(any(target_os = "windows", target_os = "macos"))
                        && t.path
                            .as_os_str()
                            .eq_ignore_ascii_case(destination.as_os_str()))
            }) {
                self.error_banner =
                    Some("That name belongs to an open tab. Choose a different name.".into());
                cx.notify();
                return;
            }
        }
        match intent {
            Intent::Note | Intent::Folder => {
                self.work(
                    "Creating…",
                    window,
                    cx,
                    move || {
                        if intent == Intent::Folder {
                            vault::create_folder(&root, &dir, &title)
                        } else {
                            vault::create_note(&root, &dir, &title, "")
                        }
                    },
                    move |this, created, window, cx| {
                        this.refresh_library(cx);
                        if intent == Intent::Note {
                            this.navigate(created, Navigation::Created, window, cx);
                        } else {
                            this.set_transient_notice(format!("Created {}", created.display()), cx);
                        }
                    },
                );
            }
            Intent::Copy => {
                let Some(tab) = self.tab() else { return };
                let write = Write::now(tab, cx);
                let library = self.library_root().map(Path::to_owned);
                self.work(
                    "Saving a copy…",
                    window,
                    cx,
                    move || {
                        if write.path != path || path.parent() != Some(dir.as_path()) {
                            return Err(io::Error::other(
                                "The active note changed. Save a copy again.",
                            ));
                        }
                        write.check_publication(library.as_deref())?;
                        vault::save_copy_with(
                            &root,
                            &path,
                            &title,
                            &write.base,
                            &write.text,
                            || {
                                if write.pending.is_empty() {
                                    return Ok(());
                                }
                                paste::materialize(&path, &write.text, &write.pending)
                            },
                        )
                    },
                    |this, created, window, cx| {
                        this.refresh_library(cx);
                        this.navigate(created, Navigation::Created, window, cx);
                    },
                );
            }
            Intent::Rename => {
                let Some(tab) = self.tab() else { return };
                let base = tab.base().clone();
                let old = path.clone();
                self.work(
                    "Renaming…",
                    window,
                    cx,
                    move || vault::rename_note(&root, &path, &title, &base),
                    move |this, new, window, cx| {
                        this.watch_task = None;
                        this.workspace.history.forget(&old);
                        if let Some(tab) = this.tab_mut() {
                            tab.path = new.clone();
                            tab.replace_base(tab.base().renamed(&new));
                        }
                        this.current_path = Some(new.clone());
                        this.rename_shelf(&old, Some(&new), cx);
                        this.refresh_library(cx);
                        this.navigate(new, Navigation::Reload, window, cx);
                    },
                );
            }
        }
    }

    pub(super) fn trash_confirmed(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.library_root().map(Path::to_owned) else {
            return;
        };
        let Some(tab) = self.tab() else { return };
        let base = tab.base().clone();
        let old = path.clone();
        self.work(
            "Moving note to Trash…",
            window,
            cx,
            move || vault::trash_note(&root, &path, &base),
            move |this, (), window, cx| {
                this.workspace.history.forget(&old);
                this.rename_shelf(&old, None, cx);
                this.remove_tab(&old, window, cx);
                this.refresh_library(cx);
            },
        );
    }

    pub(in crate::app) fn request_reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.unsaved() {
            self.present(Dialog::Reload, window, cx);
        } else if let Some(path) = self.current_path.clone() {
            self.navigate(path, Navigation::Reload, window, cx);
        }
    }

    // Do not destroy the draft if the file has been deleted or is unreadable.
    pub(super) fn reload_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab() else { return };
        let path = tab.path.clone();
        let write = Write::now(tab, cx);
        let font = self.config.font_size;
        let width = self.config.content_max_width;
        let gate = tab.gate.clone();
        self.work(
            "Reloading…",
            window,
            cx,
            move || {
                let mut opened = Opened::read(&write.path, font, width)?;
                write.discard()?;
                opened.recovered = vault::has_draft(&write.path);
                Ok((opened, write))
            },
            move |this, (opened, write), window, cx| {
                let Some(ix) = this
                    .workspace
                    .tabs
                    .iter()
                    .position(|t| Arc::ptr_eq(&t.gate, &gate))
                else {
                    return;
                };
                if !write.matches_tab(&this.workspace.tabs[ix], cx) {
                    this.error_banner = Some("Note changed. Reload cancelled.".into());
                    this.note_changed(window, cx);
                    return;
                }
                this.workspace.tabs.remove(ix);
                this.finish_navigation(path, opened, Navigation::Reload, window, cx);
            },
        );
    }

    pub(in crate::app) fn close_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_menus();
        if self.loading || !self.can_navigate(cx) || self.home_visible() {
            return;
        }
        if let Some(path) = self.current_path.clone() {
            self.request_close(path, window, cx);
        } else {
            // The Welcome Guide is not a tab.
            self.show_home(window, cx);
            if let Some(next) = self.workspace.tabs.last() {
                self.navigate(next.path.clone(), Navigation::AfterClose, window, cx);
            }
        }
    }

    pub(in crate::app) fn request_close(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || self.workspace.busy {
            return;
        }
        if self
            .workspace
            .tabs
            .iter()
            .any(|t| t.path == path && t.dirty)
        {
            self.present(Dialog::Close(path), window, cx);
        } else {
            self.remove_tab(&path, window, cx);
        }
    }

    pub(super) fn close_confirmed(
        &mut self,
        path: PathBuf,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspace.tabs.iter().find(|t| t.path == path) else {
            return;
        };
        let write = Write::now(tab, cx);
        self.work(
            "Closing note…",
            window,
            cx,
            move || {
                if keep {
                    write.backup()?;
                } else {
                    write.discard()?;
                }
                Ok(write)
            },
            move |this, write, window, cx| {
                if this
                    .workspace
                    .tabs
                    .iter()
                    .any(|tab| write.matches_tab(tab, cx))
                {
                    this.remove_tab(&path, window, cx);
                } else {
                    this.error_banner = Some("The note changed. Close cancelled.".into());
                }
            },
        );
    }

    fn remove_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.workspace.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        self.workspace.tabs.remove(ix);
        self.workspace.recent.update(path, None, cx);
        if self.current_path.as_deref() == Some(path) {
            // A failed read of the next note must not leave the closed note editable.
            self.workspace.preview_task = None;
            self.show_home(window, cx);
            if let Some(next) = self
                .workspace
                .tabs
                .get(ix.min(self.workspace.tabs.len().saturating_sub(1)))
            {
                self.navigate(next.path.clone(), Navigation::AfterClose, window, cx);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn show_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.recovery_root() else {
            self.prompt_open_folder(cx);
            return;
        };
        let dir = root.clone();
        self.work(
            "Reading recovery records…",
            window,
            cx,
            move || vault::recovery(&dir),
            move |this, records, window, cx| {
                this.present(
                    Dialog::Recovery {
                        root,
                        records: Arc::new(records),
                    },
                    window,
                    cx,
                );
            },
        );
    }

    fn recovery_root(&self) -> Option<PathBuf> {
        match (self.library_root(), self.current_path.as_ref()) {
            (Some(root), Some(path)) if !path.starts_with(root) => {
                path.parent().map(Path::to_owned)
            }
            (Some(root), _) => Some(root.to_owned()),
            (_, Some(path)) => path.parent().map(Path::to_owned),
            _ => None,
        }
    }

    pub(super) fn restore_record(
        &mut self,
        root: PathBuf,
        record: vault::Record,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dialog(window, cx);
        if record.has_pdf()
            && !self
                .library_root()
                .is_some_and(|dir| dir == root && record.path.starts_with(dir))
        {
            self.error_banner =
                Some("Open this note's folder as a library to restore PDF attachments.".into());
            cx.notify();
            return;
        }
        self.work(
            "Restoring a copy…",
            window,
            cx,
            move || vault::restore(&root, &record),
            |this, path, window, cx| {
                this.refresh_library(cx);
                this.navigate(path, Navigation::Created, window, cx);
            },
        );
    }

    pub(super) fn view_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        self.work(
            "Reading disk version…",
            window,
            cx,
            move || read_snapshot(&path),
            |this, base, window, cx| {
                let input = cx.new(|cx| NoteInput::new(base.text.to_string(), true, cx));
                cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::Escape) {
                        this.dismiss_dialog(window, cx);
                    }
                })
                .detach();
                this.present(Dialog::Disk(input), window, cx);
            },
        );
    }

    pub(in crate::app) fn guard_window_close(&mut self, window: &mut Window, cx: &Context<Self>) {
        let weak = cx.weak_entity();
        self.track_window_bounds(window, cx);
        let handle = window.window_handle();
        cx.on_app_quit(move |this, cx| {
            let session = (cx.windows().len() == 1 || cx.active_window() == Some(handle))
                .then(|| this.capture_session(cx))
                .flatten();
            // OS quits are time-limited; run metadata publication separately so
            // one slow draft cannot prevent it. Normal closes await both first.
            let metadata = session.map(|s| cx.background_executor().spawn(async move { s.save() }));
            let mut writes: Vec<_> = this
                .workspace
                .tabs
                .iter()
                .filter(|t| t.dirty)
                .map(|t| {
                    let newer = this
                        .workspace
                        .saving
                        .as_ref()
                        .is_some_and(|save| save.has_newer_edits(t, cx));
                    (Write::now(t, cx), newer)
                })
                .collect();
            writes.sort_by_key(|(w, _)| Some(&w.path) != this.current_path.as_ref());
            cx.background_executor().spawn(async move {
                for (write, newer) in writes {
                    if let Err(err) = write.shutdown_backup(newer) {
                        eprintln!(
                            "Could not back up {} at shutdown: {err}",
                            write.path.display()
                        );
                    }
                }
                if let Some(metadata) = metadata {
                    metadata.await;
                }
            })
        })
        .detach();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |view, cx| view.allow_exit(false, window, cx))
                .unwrap_or(true)
        });
    }

    fn allow_exit(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.workspace.busy {
            return false;
        }
        if self.workspace.tabs.iter().any(|tab| tab.dirty) {
            self._load_task = None;
            self.loading = false;
            self.present(Dialog::Exit(quit), window, cx);
            return false;
        }
        !self.save_session_before_exit(quit, window, cx)
    }

    pub(in crate::app) fn request_exit(
        &mut self,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.allow_exit(quit, window, cx) {
            finish_exit(quit, window, cx);
        }
    }

    pub(super) fn backup_and_exit(
        &mut self,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let writes: Vec<_> = self
            .workspace
            .tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| Write::now(t, cx))
            .collect();
        self.work(
            "Keeping drafts…",
            window,
            cx,
            move || {
                writes.iter().try_for_each(Write::backup)?;
                Ok(writes)
            },
            move |this, writes, window, cx| {
                if this
                    .workspace
                    .tabs
                    .iter()
                    .filter(|t| t.dirty)
                    .all(|t| writes.iter().any(|write| write.matches_tab(t, cx)))
                {
                    if !this.save_session_before_exit(quit, window, cx) {
                        finish_exit(quit, window, cx);
                    }
                } else {
                    this.error_banner = Some("Some notes changed. Close cancelled.".into());
                }
            },
        );
    }
}

pub(super) fn finish_exit(quit: bool, window: &mut Window, cx: &mut Context<MdViewApp>) {
    // Never quit a different window with its own unsaved notes.
    if quit && cx.windows().len() == 1 {
        cx.quit();
    } else {
        window.remove_window();
    }
}
