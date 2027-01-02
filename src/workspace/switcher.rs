//! A compact overview beside the scrollable tab strip. Never use a basename
//! or keyboard cursor as the identity of a save or close operation.
use super::dialogs::Dialog;
use super::*;
use crate::app::folder::controls::{button, save_mark, tip};

#[derive(Clone)]
pub(super) struct Switcher {
    anchor: Pixels,
    cursor: usize,
    scroll: ScrollHandle,
}

fn directory<'a>(path: &'a Path, root: Option<&'a Path>) -> &'a Path {
    let parent = path.parent().unwrap_or(path);
    match root.and_then(|r| parent.strip_prefix(r).ok()) {
        Some(relative) if relative.as_os_str().is_empty() => Path::new("."),
        Some(relative) => relative,
        None => parent,
    }
}

impl MdViewApp {
    pub(super) fn open_switcher(
        &mut self,
        anchor: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cursor = self
            .workspace
            .tabs
            .iter()
            .position(|tab| Some(&tab.path) == self.current_path.as_ref())
            .unwrap_or_default();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(cursor);
        self.present(
            Dialog::Files(Switcher {
                anchor,
                cursor,
                scroll,
            }),
            window,
            cx,
        );
    }

    pub(in crate::app) fn dismiss_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.workspace.dialog, Some(Dialog::Files(_))) {
            self.dismiss_dialog(window, cx);
        }
    }

    pub(in crate::app) fn switcher_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Dialog::Files(s)) = &mut self.workspace.dialog else {
            return;
        };
        let count = self.workspace.tabs.len();
        if count == 0 {
            return self.dismiss_dialog(window, cx);
        }
        match key {
            "up" => s.cursor = (s.cursor + count - 1) % count,
            "down" => s.cursor = (s.cursor + 1) % count,
            "home" => s.cursor = 0,
            "end" => s.cursor = count - 1,
            "enter" => {
                if let Some(tab) = self.workspace.tabs.get(s.cursor) {
                    self.choose_file(tab.path.clone(), window, cx);
                }
                return;
            }
            _ => return,
        }
        s.scroll.scroll_to_item(s.cursor);
        cx.notify();
    }

    fn choose_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_switcher(window, cx);
        if self.current_path.as_ref() != Some(&path) {
            self.open_path(path, None, window, cx);
        }
    }

    pub(super) fn render_switcher(
        &self,
        s: &Switcher,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.theme.chrome;
        let vp = window.viewport_size();
        let width = (f32::from(vp.width) - 32.).clamp(100., 370.);
        let left = (f32::from(s.anchor) - width + 16.)
            .clamp(8., (f32::from(vp.width) - width - 24.).max(8.));
        let top = TITLEBAR_HEIGHT + super::chrome::BAR_HEIGHT + 2.;
        let height = (f32::from(vp.height) - top - 36.).clamp(42., 420.);
        let mut rows = div()
            .id("open-files-list")
            .track_scroll(&s.scroll)
            .max_h(px(height))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (index, tab) in self.workspace.tabs.iter().enumerate() {
            let current = self.current_path.as_ref() == Some(&tab.path);
            let name = tab
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let dir = directory(&tab.path, self.library_root())
                .display()
                .to_string();
            let path = tab.path.clone();
            let close = path.clone();
            let row = div()
                .id(("open-file", index))
                .h(px(if dir == "." { 32. } else { 42. }))
                .flex_none()
                .flex()
                .items_center()
                .rounded(px(5.))
                .px(px(6.))
                .gap(px(4.))
                .when(index == s.cursor, |row| row.bg(hsla_from_rgb(c.active_bg)))
                .hover(move |row| row.bg(hsla_from_rgb(c.hover_bg)))
                .child(
                    div()
                        .id("choose")
                        .role(gpui::Role::Button)
                        .aria_label(path.display().to_string())
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .h_full()
                        .justify_center()
                        .pl(px(3.))
                        .tooltip(tip(self.theme, path.display().to_string()))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(hsla_from_rgb(if current { c.accent } else { c.text }))
                                .child(name),
                        )
                        .when(dir != ".", |item| {
                            item.child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(hsla_from_rgb(c.text_muted))
                                    .child(dir),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_file(path.clone(), window, cx)
                        })),
                )
                .when(tab.dirty, |row| {
                    row.child(save_mark(self.theme, &cx.weak_entity(), tab.path.clone()))
                })
                .child(
                    button(self.theme, "close", Icon::WindowClose, "Close file")
                        .size(px(24.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dismiss_switcher(window, cx);
                            this.request_close(close.clone(), window, cx);
                        })),
                );
            rows = rows.child(row);
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.dismiss_switcher(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.dismiss_switcher(window, cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .p(px(4.))
                    .rounded(px(7.))
                    .bg(hsla_from_rgb(c.menu_bg))
                    .border_1()
                    .border_color(hsla_from_rgb(c.border))
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_names_show_their_own_folder_without_hiding_outside_paths() {
        let root = Some(Path::new("notes"));
        for (path, expected) in [
            ("notes/main.md", "."),
            ("notes/驱动/main.md", "驱动"),
            ("other/main.md", "other"),
        ] {
            assert_eq!(directory(Path::new(path), root), Path::new(expected));
        }
    }
}
