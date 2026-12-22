//! Adding folders to the shared project list and removing them.
use super::*;
use crate::{
    catalog::Prompt,
    picker::{Command as C, View},
};
use unicode_width::UnicodeWidthChar;

fn tail(text: &str, width: u16) -> String {
    let mut remaining = usize::from(width);
    let mut from = text.len();
    for (i, c) in text.char_indices().rev() {
        let size = c.width().unwrap_or(0);
        if size > remaining {
            break;
        }
        remaining -= size;
        from = i;
    }
    text[from..].to_owned()
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, prompt: &Prompt) {
    let a = f.area();
    layout.targets.clear();
    let palette = theme::get();
    let width = a.width.min(76);
    let height = if matches!(prompt, Prompt::Open(p) if matches!(p.view, View::Folders | View::Review(_)))
    {
        a.height.saturating_sub(2).clamp(10, 24)
    } else {
        10
    };
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(palette.mint))
            .bg(palette.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    let bar = strip(r, r.height - 1);
    let note = strip(r, r.height - 2);
    let field = strip(r, 1);
    let button = |c| Action::Picker(c);
    match prompt {
        Prompt::Importing(..) => {
            let line =
                layout
                    .indicators
                    .progress(strip(r, 2), "Adding repositories…", palette.mint);
            row(f, r, 2, line);
        }
        Prompt::Remove(path) => {
            let grouped = app
                .trees
                .iter()
                .any(|w| w.tree.project == *path && w.tree.folder.is_some());
            row(
                f,
                r,
                0,
                if grouped {
                    "Remove separate registration?"
                } else {
                    "Remove project from all windows?"
                }
                .fg(palette.mint)
                .bold(),
            );
            row(
                f,
                r,
                2,
                if grouped {
                    "Still visible under its parent folder."
                } else {
                    "Files and sessions stay available."
                }
                .fg(palette.muted),
            );
            row(
                f,
                r,
                3,
                tail(&clean(&path.to_string_lossy()), r.width).fg(palette.text),
            );
            layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
            layout.shortcut(
                f,
                cut(bar, bar.width - 14, 14),
                "Enter",
                "Remove",
                true,
                Action::Submit,
            );
        }
        Prompt::Open(p) => {
            let title = match p.view {
                View::Review(_) => "Select repositories",
                View::Searching(_) => "Finding Git repositories",
                View::NewFolder(_) => "New folder",
                View::Edit(_) => "Go to folder",
                View::Folders => "Add to Workspace",
            };
            row(f, r, 0, title.fg(palette.mint).bold());
            layout.shortcut(
                f,
                cut(strip(r, 0), r.width - 10, 10),
                if matches!(p.view, View::Folders) {
                    "Esc"
                } else {
                    ""
                },
                if matches!(p.view, View::Folders) {
                    "Close"
                } else {
                    "× Close"
                },
                false,
                Action::Cancel,
            );
            paint(f, field, palette.base);
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            let location = home
                .as_ref()
                .and_then(|h| p.folder.strip_prefix(h).ok())
                .map(|rel| Path::new("~").join(rel));
            row(
                f,
                field,
                0,
                tail(
                    &clean(&location.as_ref().unwrap_or(&p.folder).to_string_lossy()),
                    r.width,
                )
                .fg(palette.text),
            );
            let visible = usize::from(r.height - 5);
            layout.picker_list = Rect::new(r.x, r.y + 3, r.width, visible as u16);
            let start = p.first(visible);
            let draw_entry = |f: &mut Frame,
                              layout: &mut Layout,
                              i: usize,
                              prefix: &str,
                              name: String,
                              color: Color| {
                let area = strip(r, 3 + (i - start) as u16);
                let selected = i == p.index;
                if selected {
                    paint(f, area, palette.selected);
                }
                let name = tail(&name, area.width.saturating_sub(prefix.width() as u16 + 2));
                row(
                    f,
                    area,
                    0,
                    Line::from(vec![
                        (if selected { "› " } else { "  " }).fg(palette.mint),
                        prefix.to_owned().fg(color),
                        name.fg(if selected { palette.mint } else { color }),
                    ]),
                );
                layout.add(area, button(C::Row(i)));
            };
            match &p.view {
                View::Folders => {
                    layout.add(field, button(C::Edit));
                    let nav = strip(r, 2);
                    layout.button(f, cut(nav, 0, 7), "← Up", false, button(C::Up));
                    layout.shortcut(f, cut(nav, 8, 7), "h", "Home", false, button(C::Home));
                    layout.shortcut(
                        f,
                        cut(nav, 16, 10),
                        ".",
                        "Hidden",
                        p.hidden,
                        button(C::Hidden),
                    );
                    layout.shortcut(f, cut(nav, 27, 12), "F2", "Path", false, button(C::Edit));
                    for (i, path) in p.folders.iter().enumerate().skip(start).take(visible) {
                        draw_entry(
                            f,
                            layout,
                            i,
                            "▸ ",
                            format!("{}/", label(path)),
                            palette.text,
                        );
                    }
                    if p.folders.is_empty() {
                        row(f, r, 3, "  No visible subfolders".fg(palette.muted));
                    }
                    row(
                        f,
                        note,
                        0,
                        Line::from(vec![
                            keycap("Enter"),
                            " Open   ".fg(palette.muted),
                            keycap("Backspace"),
                            " Up".fg(palette.muted),
                        ]),
                    );
                    if !p.folders.is_empty() {
                        let pos = format!("{}/{}", p.index + 1, p.folders.len());
                        row(
                            f,
                            note,
                            0,
                            Line::from(pos).right_aligned().fg(palette.muted),
                        );
                    }
                    // Three equal actions fit in one row down to the minimum window.
                    let width = (bar.width - 2) / 3;
                    let actions = [
                        ("a", "Add folder", Action::Submit),
                        ("n", "New folder", button(C::NewFolder)),
                        ("s", "Find repos", button(C::Scan)),
                    ];
                    for (slot, (key, label, action)) in actions.into_iter().enumerate() {
                        let x = [0, (bar.width - width) / 2, bar.width - width][slot];
                        let area = cut(bar, x, width);
                        paint(f, area, palette.base);
                        layout.shortcut(f, area, key, label, slot == 0, action);
                    }
                }
                View::Edit(text) | View::NewFolder(text) => {
                    let create = matches!(p.view, View::NewFolder(_));
                    let input = strip(r, 4);
                    let hint = if create {
                        "Name of the new folder"
                    } else {
                        "Path · absolute, relative or ~/"
                    };
                    row(f, r, 3, hint.fg(palette.muted));
                    paint(f, input, palette.base);
                    let value = tail(text, input.width - 1);
                    f.set_cursor_position((input.x + value.width() as u16, input.y));
                    row(f, input, 0, value.fg(palette.text));
                    if create {
                        row(
                            f,
                            note,
                            0,
                            "Adds an empty folder to Workspace.".fg(palette.muted),
                        );
                    }
                    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Back", false, button(C::Back));
                    layout.shortcut(
                        f,
                        cut(bar, r.width - 22, 22),
                        "Enter",
                        if create { "Create & add" } else { "Go" },
                        true,
                        Action::Submit,
                    );
                }
                View::Searching(_) => {
                    let line = layout.indicators.progress(
                        strip(r, 3),
                        "Searching subfolders…",
                        palette.text,
                    );
                    row(f, r, 3, line);
                    layout.shortcut(f, cut(bar, 0, 14), "Esc", "Stop", true, button(C::Back));
                }
                View::Review(rows) => {
                    let n = rows.iter().filter(|row| row.checked).count();
                    let available = rows.iter().filter(|row| !row.registered).count();
                    row(
                        f,
                        r,
                        2,
                        format!("{n} selected · {} found", rows.len()).fg(palette.muted),
                    );
                    if available > 0 {
                        layout.shortcut(
                            f,
                            cut(strip(r, 2), r.width - 15, 15),
                            "a",
                            if n == available {
                                "Clear all"
                            } else {
                                "Select all"
                            },
                            false,
                            button(C::All),
                        );
                    }
                    if rows.is_empty() {
                        row(f, r, 3, "No Git repositories found".fg(palette.gold));
                    }
                    for (i, choice) in rows.iter().enumerate().skip(start).take(visible) {
                        let path = choice
                            .path
                            .strip_prefix(&p.folder)
                            .ok()
                            .filter(|path| !path.as_os_str().is_empty())
                            .unwrap_or(&choice.path);
                        let (mark, color) = if choice.registered {
                            ("Added  ", palette.muted)
                        } else if choice.checked {
                            ("[x] ", palette.mint)
                        } else {
                            ("[ ] ", palette.text)
                        };
                        draw_entry(f, layout, i, mark, clean(&path.to_string_lossy()), color);
                    }
                    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Back", false, button(C::Back));
                    if available == 0 && !rows.is_empty() {
                        row(
                            f,
                            note,
                            0,
                            "All repositories already added.".fg(palette.muted),
                        );
                    } else if available > 0 {
                        row(
                            f,
                            note,
                            0,
                            Line::from(vec![
                                keycap("Space"),
                                " Toggle selection".fg(palette.muted),
                            ]),
                        );
                    }
                    if n > 0 {
                        layout.shortcut(
                            f,
                            cut(bar, r.width - 20, 20),
                            "Enter",
                            &format!("Add {n}"),
                            true,
                            Action::Submit,
                        );
                    }
                }
            }
        }
    }
    if let Some(error) = &app.error {
        paint(f, note, palette.side);
        row(f, note, 0, error.clone().fg(palette.red));
    }
}
