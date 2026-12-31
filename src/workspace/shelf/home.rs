//! Home is a small view of the in-memory shelf, not another library scan.
use super::*;

const HOME_ROWS: usize = 6;

impl Entries {
    fn home_rows(&self, root: Option<&Path>) -> [(&'static str, Vec<&Entry>); 2] {
        let visible = |e: &&Entry| Some(e.path.as_path()) != root;
        let mut recent: Vec<_> = self
            .recent
            .iter()
            .filter(visible)
            .filter(|e| !self.pinned(&e.path))
            .take(HOME_ROWS)
            .collect();
        // Reserve room for both groups, then lend unused places to the other.
        let pins: Vec<_> = self
            .pins
            .iter()
            .filter(visible)
            .take(HOME_ROWS - recent.len().min(HOME_ROWS / 2))
            .collect();
        recent.truncate(HOME_ROWS - pins.len());
        [("PINNED", pins), ("RECENT", recent)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommandStyle {
    Primary,
    Secondary,
    Link,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl MdViewApp {
    pub(in crate::app) fn render_home(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use CommandStyle::{Link, Primary, Secondary};

        let theme = self.theme;
        let c = theme.chrome;
        let text = hsla_from_rgb(c.text);
        let muted = hsla_from_rgb(c.text_muted);
        let accent = hsla_from_rgb(c.accent);
        let background = hsla_from_rgb(c.window_bg);
        let root = self.library_root();
        let width = f32::from(window.viewport_size().width)
            - if self.show_sidebar {
                self.config.sidebar_width
            } else {
                0.
            };
        let compact = width < 610.;
        let control = |id: ElementId, label: String, primary: bool| {
            let hover = if primary {
                accent.blend(text.opacity(0.13))
            } else {
                hsla_from_rgb(c.hover_bg)
            };
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .focus_visible(move |s| s.border_color(if primary { text } else { accent }))
                .border_1()
                .border_color(transparent_black())
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
        };
        let command = |label: &'static str,
                       icon: Icon,
                       binding: Option<KeyAction>,
                       style: CommandStyle,
                       run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let primary = style == Primary;
            let link = style == Link;
            let fg = if primary { background } else { muted };
            control(label.into(), label.into(), primary)
                .h(px(if link { 29. } else { 36. }))
                .px(px(if link { 7. } else { 11. }))
                .max_w_full()
                .when(compact && !link, |el| el.w_full())
                .when(primary, |el| el.bg(accent))
                .text_color(if primary || link { fg } else { text })
                .text_size(px(if link { 12.5 } else { 14. }))
                .font_weight(FontWeight::MEDIUM)
                .child(icon_svg(icon, if link { 14. } else { 16. }, fg))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(compact && !link, |el| el.flex_1())
                        .child(label),
                )
                .when_some(binding, |el, key| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(fg)
                            .child(self.config.keybindings.display(key)),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.shelf_open_allowed(OpenFrom::Home) {
                        // A newly opened native picker need not change the load generation.
                        this.workspace.shelf.opening = None;
                        run(this, window, cx);
                    }
                }))
        };
        let open_folder = |style| {
            command(
                "Open Folder",
                Icon::FolderOpen,
                None,
                style,
                |this, _, cx| this.prompt_open_folder(cx),
            )
        };
        let new_note = |style| {
            command(
                "New Note",
                Icon::Plus,
                Some(KeyAction::NewNote),
                style,
                |this, window, cx| this.new_here(false, window, cx),
            )
        };
        let actions = div()
            .mt(px(20.))
            .flex()
            .gap(px(6.))
            .when_else(compact, |el| el.flex_col(), |el| el.flex_wrap())
            .when_else(
                root.is_some(),
                |el| {
                    el.child(new_note(Primary)).when(!self.show_sidebar, |el| {
                        el.child(command(
                            "Search Library",
                            Icon::Search,
                            Some(KeyAction::SearchLibrary),
                            Secondary,
                            Self::search_library,
                        ))
                    })
                },
                |el| el.child(open_folder(Primary)).child(new_note(Secondary)),
            )
            .child(command(
                "Open File",
                Icon::FileText,
                Some(KeyAction::OpenFile),
                Secondary,
                Self::prompt_open_file,
            ));

        let mut page = div()
            .w_full()
            .max_w(px(630.))
            .flex_none()
            .flex()
            .flex_col()
            .text_size(px(14.))
            .text_color(text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon_svg(
                        if root.is_some() {
                            Icon::Folder
                        } else {
                            Icon::Markdown
                        },
                        24.,
                        muted,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(22.))
                            .child(root.map(name).unwrap_or_else(|| "Welcome to mdview".into())),
                    ),
            )
            .when(root.is_none(), |el| {
                el.child(div().mt(px(7.)).text_color(muted).child(
                    "Open a folder to browse and search your Markdown notes. No import needed.",
                ))
            })
            .child(actions);

        if let Some(entries) = &self.workspace.shelf.view.entries {
            let mut first = true;
            for (label, rows) in entries.home_rows(root) {
                if rows.is_empty() {
                    continue;
                }
                let heading = div()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child(label),
                    )
                    .when(first, |el| {
                        el.child(command(
                            "Library Shelf",
                            Icon::Shelf,
                            None,
                            Link,
                            Self::open_shelf,
                        ))
                    });
                let mut section = div()
                    .id(label)
                    .mt(px(if first { 24. } else { 12. }))
                    .flex()
                    .flex_col()
                    .child(heading);
                first = false;
                for entry in rows {
                    let path = entry.path.display().to_string();
                    let parent = entry
                        .path
                        .parent()
                        .map(|dir| {
                            if let Some(relative) =
                                root.and_then(|base| dir.strip_prefix(base).ok())
                            {
                                relative.display().to_string()
                            } else {
                                name(dir)
                            }
                        })
                        .filter(|s| !s.is_empty());
                    let icon = if entry.folder {
                        Icon::Folder
                    } else {
                        Icon::FileText
                    };
                    let target = entry.clone();
                    section = section.child(
                        control(path.clone().into(), format!("Open {path}"), false)
                            .h(px(35.))
                            .px(px(8.))
                            .tooltip(tip(theme, path))
                            .child(icon_svg(icon, 15., muted))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(parent.is_some(), |el| el.max_w(gpui::relative(0.56)))
                                    .child(name(&entry.path)),
                            )
                            .when_some(parent, |el, parent| {
                                el.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child(parent),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_shelf_entry(target.clone(), OpenFrom::Home, window, cx);
                            })),
                    );
                }
                page = page.child(section);
            }
        }
        page = page.child(
            div()
                .mt(px(24.))
                .pt(px(10.))
                .border_t_1()
                .border_color(hsla_from_rgb(c.border_subtle))
                .flex()
                .flex_wrap()
                .justify_between()
                .child(command(
                    "Welcome Guide",
                    Icon::FileText,
                    None,
                    Link,
                    Self::open_welcome_guide,
                ))
                .when(root.is_some(), |el| el.child(open_folder(Link))),
        );

        // Bias toward the upper third and scroll rather than squeezing short windows.
        div()
            .id("home")
            .w_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(px(if compact { 16. } else { 28. }))
            .child(div().min_h(px(24.)).flex_grow(1.))
            .child(page)
            .child(div().min_h(px(24.)).flex_grow(2.))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_skips_the_current_library_and_shares_six_rows_without_duplicates() {
        let root = Path::new("旅行");
        let mut entries = Entries {
            pins: vec![Entry {
                path: root.to_owned(),
                folder: true,
            }],
            recent: Vec::new(),
        };
        for i in 0..10 {
            entries.recent.push(Entry {
                path: root.join(format!("記事 {i}.md")),
                folder: false,
            });
        }
        entries.pins.extend_from_slice(&entries.recent[..5]);
        let [(_, pins), (_, recent)] = entries.home_rows(Some(root));
        assert_eq!(pins, entries.pins[1..4].iter().collect::<Vec<_>>());
        assert_eq!(recent, entries.recent[5..8].iter().collect::<Vec<_>>());
        entries.pins.truncate(2);
        let [(_, pins), (_, recent)] = entries.home_rows(Some(root));
        assert_eq!((pins.len(), recent.len()), (1, 5));
    }
}
