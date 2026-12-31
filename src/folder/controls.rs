//! Common controls for library rows, search hits and the root toolbar.

use gpui::{anchored, deferred, AnyView, Div, Stateful};

use super::*;

pub(super) fn label(text: String) -> Div {
    clipped(text).flex_1()
}

pub(super) fn clipped(text: String) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text)
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

struct Tip(Theme, String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chrome = self.0.chrome;
        div()
            .max_w(px(420.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border))
            .bg(hsla_from_rgb(chrome.menu_bg))
            .text_size(px(12.))
            .text_color(hsla_from_rgb(chrome.text))
            .child(self.1.clone())
    }
}

pub(in crate::app) fn tip(
    theme: Theme,
    text: impl Into<String>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(theme, text.clone())).into()
}

/// Shared treatment for the Files / Outline and Read / Split / Source switches.
pub(in crate::app) fn segment(
    theme: Theme,
    id: &'static str,
    icon: Icon,
    label: &'static str,
    active: bool,
    compact: bool,
) -> Stateful<Div> {
    let c = theme.chrome;
    let fg = hsla_from_rgb(if active { c.accent } else { c.text_muted });
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(px(30.))
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.5))
        .text_color(fg)
        .when(active, |el| {
            el.bg(hsla_from_rgb(c.window_bg))
                .border_color(hsla_from_rgb(c.border_subtle))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .child(icon_svg(icon, 14., fg))
        .when(!compact, |el| el.child(label))
}

pub(in crate::app) fn button(
    theme: Theme,
    id: &'static str,
    icon: Icon,
    hint: &'static str,
) -> Stateful<Div> {
    let chrome = theme.chrome;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(hint)
        .focusable()
        .tab_stop(true)
        .focus_visible(move |s| s.opacity(1.).bg(hsla_from_rgb(chrome.active_bg)))
        .size(px(22.))
        .flex_none()
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
        .tooltip(tip(theme, hint))
        .child(icon_svg(icon, 14., hsla_from_rgb(chrome.text_muted)))
}

pub(super) fn library_row(theme: Theme, selected: bool) -> Div {
    let chrome = theme.chrome;
    div()
        .group("library-row")
        .w_full()
        .flex()
        .items_center()
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(hsla_from_rgb(chrome.text))
        .when(selected, |el| {
            el.bg(hsla_from_rgb(chrome.accent).opacity(0.11))
                .text_color(hsla_from_rgb(chrome.accent))
        })
        .when(!selected, |el| {
            el.hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
        })
}

pub(super) fn more(
    theme: Theme,
    app: &WeakEntity<MdViewApp>,
    path: &Path,
    directory: bool,
    always_visible: bool,
) -> Stateful<Div> {
    let app = app.clone();
    let path = path.to_owned();
    button(theme, "library-more", Icon::More, "More actions")
        .aria_label(format!("Actions for {}", file_name(&path)))
        // Keep a stable hit target and tab stop even when the icon is faded out.
        .when(!always_visible, |el| {
            el.opacity(0.).group_hover("library-row", |s| s.opacity(1.))
        })
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let _ = app.update(cx, |view, cx| {
                view.show_library_menu(path.clone(), directory, event.position(), window, cx)
            });
        })
}

pub(super) fn right_click(
    app: &WeakEntity<MdViewApp>,
    path: &Path,
    directory: bool,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let app = app.clone();
    let path = path.to_owned();
    move |event, window, cx| {
        cx.stop_propagation();
        let _ = app.update(cx, |view, cx| {
            view.show_library_menu(path.clone(), directory, event.position, window, cx)
        });
    }
}

#[derive(Clone, Copy)]
enum Command {
    Note,
    Folder,
    Rename,
    Trash,
    MarkdownLink,
    Relative,
    Absolute,
    Refresh,
    Close,
}

impl Command {
    fn label(self) -> &'static str {
        match self {
            Self::Note => "New Note…",
            Self::Folder => "New Folder…",
            Self::Rename => "Rename…",
            Self::Trash => "Move to Trash…",
            Self::MarkdownLink => "Copy Markdown Link",
            Self::Relative => "Copy Relative Path",
            Self::Absolute => "Copy Absolute Path",
            Self::Refresh => "Refresh Library",
            Self::Close => "Close Folder",
        }
    }
}

/// Use standard relative Markdown links, not application-specific IDs. Leave
/// Unicode readable but encode punctuation that could end a link destination.
fn markdown_link(from: &Path, target: &Path) -> Option<String> {
    use percent_encoding::{utf8_percent_encode, CONTROLS};
    const RESERVED: &percent_encoding::AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'%')
        .add(b'#')
        .add(b'?')
        .add(b'(')
        .add(b')')
        .add(b'<')
        .add(b'>')
        .add(b'\\')
        .add(b':')
        .add(b'&');
    let mut common = from.parent()?;
    let mut url = String::new();
    while !target.starts_with(common) {
        common = common.parent()?;
        url.push_str("../");
    }
    for part in target.strip_prefix(common).ok()?.components() {
        if !url.is_empty() && !url.ends_with('/') {
            url.push('/');
        }
        url.push_str(&utf8_percent_encode(part.as_os_str().to_str()?, RESERVED).to_string());
    }
    let name = target
        .file_stem()?
        .to_str()?
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    Some(format!("[{name}]({url})"))
}

#[cfg(test)]
#[test]
fn links_round_trip_cross_folder_and_reserved_characters() {
    let from = Path::new("root/notes/index.md");
    let target = Path::new("root/驱动/FOC [1] (#2)%.md");
    let link = markdown_link(from, target).unwrap();
    assert!(link.starts_with(r"[FOC \[1\] (#2)%](../"));
    let (_, url) = link.split_once("](").unwrap();
    let LinkTarget::LocalMarkdown { path, anchor: None } =
        classify_link(url.trim_end_matches(')'), from.parent())
    else {
        panic!("invalid link")
    };
    assert_eq!(
        workspace::note_path(path),
        workspace::note_path(target.to_owned())
    );
}

pub(super) struct RowMenu {
    path: PathBuf,
    directory: bool,
    position: Point<Pixels>,
    focus: FocusHandle,
    commands: Vec<Command>,
    selected: Option<usize>,
}

impl MdViewApp {
    fn show_library_menu(
        &mut self,
        path: PathBuf,
        directory: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_menus();
        let Some(folder) = &mut self.folder else {
            return;
        };
        let mut commands = vec![Command::Note, Command::Folder];
        if !directory
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            commands.extend([Command::Rename, Command::Trash]);
        }
        if !directory
            && self
                .current_path
                .as_deref()
                .is_some_and(|p| p.starts_with(&folder.root) && is_markdown(p))
        {
            commands.push(Command::MarkdownLink);
        }
        commands.extend([Command::Relative, Command::Absolute]);
        if path == folder.root {
            commands.extend([Command::Refresh, Command::Close]);
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        folder.menu = Some(RowMenu {
            path,
            directory,
            position,
            focus,
            commands,
            selected: None,
        });
        cx.notify();
    }

    fn dismiss_library_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RowMenu> {
        let menu = self.folder.as_mut()?.menu.take()?;
        if menu.focus.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
        Some(menu)
    }

    fn library_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.dismiss_library_menu(window, cx) else {
            return;
        };
        let path = menu.path;
        match command {
            Command::Note | Command::Folder => {
                let parent = if menu.directory {
                    path
                } else {
                    path.parent().unwrap_or(&path).to_owned()
                };
                self.request_new(parent, matches!(command, Command::Folder), window, cx);
            }
            Command::Rename => self.request_rename(path, window, cx),
            Command::Trash => self.request_trash(path, window, cx),
            Command::MarkdownLink => {
                if let Some(link) = self
                    .current_path
                    .as_deref()
                    .and_then(|from| markdown_link(from, &path))
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    self.set_transient_notice("Link copied relative to the active note", cx);
                } else {
                    self.set_transient_notice("Cannot represent this path in Markdown", cx);
                }
            }
            Command::Relative | Command::Absolute => {
                let copied = if matches!(command, Command::Relative) {
                    let Some(relative) = self
                        .library_root()
                        .and_then(|root| path.strip_prefix(root).ok())
                    else {
                        return;
                    };
                    if relative.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        relative
                    }
                } else {
                    &path
                };
                cx.write_to_clipboard(ClipboardItem::new_string(
                    copied.to_string_lossy().into_owned(),
                ));
                self.set_transient_notice("Path copied", cx);
            }
            Command::Refresh => self.refresh_library(cx),
            Command::Close => {
                self.folder = None;
                self.show_sidebar = false;
                cx.notify();
            }
        }
    }

    fn library_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.folder.as_mut().and_then(|f| f.menu.as_mut()) else {
            return;
        };
        let count = menu.commands.len();
        match event.keystroke.key.as_str() {
            "escape" => {
                self.dismiss_library_menu(window, cx);
            }
            "down" => menu.selected = Some(menu.selected.map_or(0, |i| (i + 1) % count)),
            "up" => menu.selected = Some((menu.selected.unwrap_or(0) + count - 1) % count),
            "enter" => {
                let command = menu.commands[menu.selected.unwrap_or(0)];
                self.library_command(command, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_library_menu(&self, menu: &RowMenu, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let mut items = div()
            .id("library-row-menu")
            .role(gpui::Role::Menu)
            .aria_label(file_name(&menu.path))
            .track_focus(&menu.focus)
            .occlude()
            .flex()
            .flex_col()
            .w(px(206.))
            .p(px(4.))
            .rounded(px(7.))
            .border_1()
            .shadow_md()
            .border_color(hsla_from_rgb(chrome.border))
            .bg(hsla_from_rgb(chrome.menu_bg))
            .on_key_down(cx.listener(Self::library_menu_key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.dismiss_library_menu(window, cx);
            }))
            .child(
                div()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .mb(px(3.))
                    .border_b_1()
                    .border_color(hsla_from_rgb(chrome.border_subtle))
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(file_name(&menu.path))),
            );
        for (index, &command) in menu.commands.iter().enumerate() {
            if matches!(command, Command::Relative | Command::Refresh) {
                items = items.child(menu_separator(self.theme));
            }
            items = items.child(
                div()
                    .id(("library-command", index))
                    .role(gpui::Role::MenuItem)
                    .aria_label(command.label())
                    .h(px(27.))
                    .w_full()
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(4.))
                    .text_size(px(12.5))
                    .text_color(hsla_from_rgb(chrome.text))
                    .cursor_pointer()
                    .when(menu.selected == Some(index), |el| {
                        el.aria_active_descendant()
                            .bg(hsla_from_rgb(chrome.active_bg))
                    })
                    .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.library_command(command, window, cx)
                    }))
                    .child(command.label()),
            );
        }
        // Outside both the virtual list's clip and the sidebar's width. Also
        // works for the last visible item in a very narrow, short window.
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(items),
        )
        .priority(1)
        .into_any_element()
    }

    pub(in super::super) fn render_folder_toolbar(
        &self,
        folder: &FolderBrowser,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let chrome = theme.chrome;
        let app = cx.weak_entity();
        let parent = folder.root.clone();
        let can_collapse = !folder.branches.is_empty() && folder.panel.is_none();
        let caption = folder.panel.as_ref().and_then(SearchPanel::caption);
        let show_name = caption.is_none() || self.config.sidebar_width >= 205.;
        let row = div()
            .id("library-root")
            .w_full()
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .on_mouse_down(MouseButton::Right, right_click(&app, &folder.root, true))
            .child(
                div()
                    .id("folder-switch")
                    .role(gpui::Role::Button)
                    .aria_label("Open another folder")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| s.bg(hsla_from_rgb(chrome.active_bg)))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .tooltip(tip(
                        theme,
                        format!("Open another folder…\n{}", folder.root.display()),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.prompt_open_folder(cx)))
                    .child(icon_svg(
                        Icon::FolderOpen,
                        14.,
                        hsla_from_rgb(chrome.text_muted),
                    ))
                    .when(show_name, |el| {
                        el.flex_1().min_w_0().child(
                            label(file_name(&folder.root).to_uppercase())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla_from_rgb(chrome.text_muted)),
                        )
                    }),
            )
            .when_some(caption, |el, caption| {
                el.child(
                    clipped(caption.clone())
                        .id("library-match-count")
                        .when(show_name, |el| el.max_w(px(80.)))
                        .when(!show_name, |el| el.flex_1())
                        .text_size(px(11.))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .tooltip(tip(theme, caption)),
                )
            })
            .child(
                button(theme, "library-new", Icon::Plus, "New note").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.request_new(parent.clone(), false, window, cx);
                    },
                )),
            )
            .when(can_collapse, |el| {
                el.child(
                    button(
                        theme,
                        "folder-collapse-all",
                        Icon::CollapseAll,
                        "Collapse all folders",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.collapse_all_tree_dirs(cx))),
                )
            })
            .when(folder.watch_failed, |el| {
                el.child(
                    button(theme, "library-refresh", Icon::RotateCcw, "Refresh library")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_library(cx))),
                )
            })
            .child(more(theme, &app, &folder.root, true, true));
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border_subtle))
            .child(
                div()
                    .w_full()
                    .px(px(8.))
                    .pt(px(8.))
                    .child(self.render_library_search(folder.panel.as_ref(), cx)),
            )
            .child(row)
            .when(folder.watch_failed, |el| {
                el.child(
                    div()
                        .px(px(8.))
                        .pb(px(5.))
                        .text_size(px(11.))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .child("Live updates unavailable. Refresh to retry."),
                )
            })
            .when_some(folder.menu.as_ref(), |el, menu| {
                el.child(self.render_library_menu(menu, cx))
            })
            .into_any_element()
    }
}
