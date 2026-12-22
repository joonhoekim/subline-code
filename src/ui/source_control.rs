use super::*;
use crate::{changes::view::Node, tree};

pub(super) fn toolbar(f: &mut Frame, layout: &mut Layout, app: &App) {
    let bar = strip(layout.right, 1);
    let tree = app.current().change_tree;
    let review = if bar.width >= 32 { 10 } else { 8 };
    let width = (bar.width.saturating_sub(review + 4) / 2).min(9);
    for (i, name) in ["List", "Tree"].into_iter().enumerate() {
        let mode = i == 1;
        layout.button(
            f,
            cut(bar, 1 + width * i as u16, width),
            name,
            tree == mode,
            Action::Changes(ChangeAction::Tree(mode)),
        );
    }
    let slot = cut(bar, bar.width.saturating_sub(review + 3), review);
    let all = Action::Review(crate::app::ReviewAction::Choose);
    layout.button(f, slot, "Review", false, all);
}

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, body: Rect) {
    let body = super::staging::footer(f, layout, app, body);
    let body = super::branch::line(f, layout, app, body);
    let w = app.current();
    let marks = app.marks();
    let report = &w.changes;
    let rows = w.change_rows();
    if rows.lines.is_empty() {
        let message = if w.changes_requested {
            format!(
                "{} Checking repositories…",
                layout.indicators.busy(body, " ")
            )
        } else {
            format!(
                "  {}",
                clean(report.error.as_deref().unwrap_or("Working tree clean"))
            )
        };
        row(f, body, 0, message.fg(theme::get().muted));
        return;
    }
    let selected = rows.selected(w.change);
    let height = body.height as usize;
    let capacity = height - usize::from(rows.lines.len() > height);
    let first = w
        .change_view
        .layout(rows.lines.len(), capacity, selected.unwrap_or(0));
    // Keep the current checkout and section clickable when their headings
    // have scrolled away. Split the pinned row when both are present.
    let pin = cut(strip(body, 0), 1, body.width);
    let mut line = first;
    let mut section = None;
    let mut repo = None;
    while let Some(parent) = rows.lines[line].parent {
        match rows.lines[parent].node {
            Node::Repo(_) => repo = Some(parent),
            Node::Section(_) => section = Some(parent),
            _ => {}
        }
        line = parent;
    }
    let split = match (repo, section) {
        (Some(_), Some(_)) => pin.width.saturating_sub(13).min(pin.width / 2),
        (Some(_), None) => pin.width,
        _ => 0,
    };
    if let Some(line) = repo {
        heading(f, layout, w, cut(pin, 0, split), line, section.is_some());
    }
    if let Some(line) = section {
        heading(
            f,
            layout,
            w,
            cut(pin, split, pin.width),
            line,
            repo.is_some(),
        );
    }
    let pinned = usize::from(repo.is_some() || section.is_some());
    for (area, line) in body.rows().skip(pinned).zip(first..rows.lines.len()) {
        let entry = &rows.lines[line];
        let marked = app.focus_right && selected == Some(line);
        let chosen =
            matches!(entry.node, Node::File) && marks.contains(&report.items[entry.index].key);
        if marked || chosen {
            paint(f, area, theme::get().selected);
        }
        if chosen {
            row(f, cut(area, 0, 1), 0, "✓".fg(theme::get().mint));
        }
        let area = cut(area, 1, area.width);
        let area = super::staging::row_button(f, layout, w, area, line);
        match &entry.node {
            Node::Repo(_) | Node::Section(_) => heading(f, layout, w, area, line, false),
            Node::Directory(_) | Node::File => {
                let action = if matches!(entry.node, Node::File) {
                    Action::View(ViewAction::Open(entry.index))
                } else {
                    Action::Changes(ChangeAction::Fold(line))
                };
                layout.add(area, action);
                path_row(f, app, area, line, marked);
            }
        }
    }
}

fn heading(
    f: &mut Frame,
    layout: &mut Layout,
    w: &Worktree,
    area: Rect,
    line: usize,
    compact: bool,
) {
    let p = theme::get();
    let entry = &w.change_rows().lines[line];
    let (name, summary, ink, enabled) = match entry.node {
        Node::Repo(i) => {
            let group = &w.changes.groups[i];
            let name = label(&group.dir);
            if group.error.is_some() {
                (name, "Unavailable".to_owned(), p.red, false)
            } else if group.range.is_empty() {
                (name, super::branch::beside(group, "Clean"), p.muted, false)
            } else {
                let count = group.range.len().to_string();
                (name, super::branch::beside(group, &count), p.blue, true)
            }
        }
        Node::Section(count) => {
            let item = &w.changes.items[entry.index];
            let mut name = item.key.kind.label().to_owned();
            if !compact && let Some(base) = &item.comparison {
                let width = area
                    .width
                    .saturating_sub((name.width() + count.to_string().len() + 7) as u16);
                if width > 0 {
                    name.push_str(" · ");
                    name.push_str(&tree::fit(&clean(&base.label), width));
                }
            }
            (name, count.to_string(), p.muted, true)
        }
        _ => unreachable!(),
    };
    let prefix = if !enabled {
        "  "
    } else if entry.folded {
        "▸ "
    } else {
        "▾ "
    };
    let end = if compact {
        1
    } else {
        summary.width() as u16 + 2
    };
    let room = area.width.saturating_sub(end + 2);
    row(
        f,
        area,
        0,
        format!("{prefix}{}", tree::fit(&name, room)).fg(ink).bold(),
    );
    if !compact {
        row(
            f,
            area,
            0,
            Line::from(format!("{summary} ").fg(ink)).right_aligned(),
        );
    }
    if enabled {
        layout.add(area, Action::Changes(ChangeAction::Fold(line)));
    }
}

fn path_row(f: &mut Frame, app: &App, area: Rect, line: usize, marked: bool) {
    let w = app.current();
    let p = theme::get();
    let rows = w.change_rows();
    let entry = &rows.lines[line];
    let item = &w.changes.items[entry.index];
    let color = if marked { p.mint } else { p.text };
    let guide = if w.change_tree {
        rows.guides(line, area.width.saturating_sub(12))
    } else if marked {
        "› ".into()
    } else {
        "  ".into()
    };
    let mut marks = String::new();
    let (name, glyph) = if let Node::Directory(dir) = &entry.node {
        (label(dir), if entry.folded { "▸ " } else { "▾ " })
    } else {
        let path = &item.key.path;
        let name = if w.change_tree {
            label(path)
        } else {
            let relative = rows
                .repo(line)
                .and_then(|i| path.strip_prefix(&w.changes.groups[i].dir).ok())
                .unwrap_or(path);
            clean(&relative.to_string_lossy())
        };
        let ink = match item.status.trim() {
            "D" | "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => p.red,
            "A" | "??" => p.mint,
            _ => p.gold,
        };
        row(
            f,
            area,
            0,
            Line::from(format!("{} ", item.status).fg(ink)).right_aligned(),
        );
        let notes = app.book().open().filter(|n| n.path == *path).count();
        if notes > 0 {
            marks = format!(" ●{notes}");
        }
        (name, if w.change_tree { "─ " } else { "" })
    };
    let width = area
        .width
        .saturating_sub((glyph.width() + guide.width() + marks.width() + 4) as u16);
    row(
        f,
        area,
        0,
        Line::from(vec![
            guide.fg(if marked { p.mint } else { p.muted }),
            glyph.fg(if matches!(entry.node, Node::Directory(_)) {
                p.blue
            } else {
                p.muted
            }),
            tree::fit(&name, width).fg(color),
            marks.fg(p.gold),
        ]),
    );
}
