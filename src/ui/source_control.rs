use super::*;

fn heading(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    area: Rect,
    index: usize,
    pinned: Option<&str>,
) {
    let w = app.current();
    let group = &w.changes.groups[index];
    let p = theme::get();
    let (prefix, summary, ink) = if group.error.is_some() {
        ("  ", "Unavailable".to_owned(), p.red)
    } else if group.range.is_empty() {
        ("  ", "Clean".to_owned(), p.muted)
    } else {
        layout.add(area, Action::ToggleChanges(index));
        let folded = w.folded_changes.contains(&group.dir);
        if folded && app.focus_right && group.range.contains(&w.change) {
            paint(f, area, p.selected);
        }
        (
            if folded { "▸ " } else { "▾ " },
            pinned.map_or_else(|| group.range.len().to_string(), str::to_owned),
            p.gold,
        )
    };
    let name = cut(
        area,
        0,
        area.width.saturating_sub(summary.width() as u16 + 2),
    );
    row(
        f,
        name,
        0,
        format!("{prefix}{}", label(&group.dir)).fg(p.blue).bold(),
    );
    row(
        f,
        area,
        0,
        Line::from(format!("{summary} ").fg(ink)).right_aligned(),
    );
}

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, body: Rect) {
    let w = app.current();
    let p = theme::get();
    let report = &w.changes;
    if report.items.is_empty() && report.groups.is_empty() {
        let message = if w.changes_requested {
            "Checking repositories…"
        } else {
            report.error.as_deref().unwrap_or("Working tree clean")
        };
        row(f, body, 0, format!("  {}", clean(message)).fg(p.muted));
        return;
    }

    // A heading occupies a screen row, but file selection is always keyed
    // by its index in the report, even when other sections are folded.
    let mut count = 0;
    let mut selected = 0;
    let mut headers = Vec::new();
    let mut sections = Vec::new();
    for i in 0..report.groups.len().max(1) {
        let group = report.groups.get(i);
        let mut range = 0..report.items.len();
        if let Some(g) = group {
            headers.push((count, i));
            if g.range.contains(&w.change) {
                selected = count;
            }
            count += 1;
            if w.folded_changes.contains(&g.dir) {
                continue;
            }
            range = g.range.clone();
        }
        for files in report.sections(range) {
            if files.contains(&w.change) {
                selected = count + 1 + w.change - files.start;
            }
            let start = count;
            count += 1 + files.len();
            sections.push((start, i, files));
        }
    }
    let height = body.height as usize;
    let first = w.change_view.layout(count, height, selected);
    let visible = first..first + height;
    for (line, i) in headers {
        if visible.contains(&line) {
            heading(f, layout, app, strip(body, (line - first) as u16), i, None);
        }
    }
    for (start, i, files) in sections {
        if start >= visible.end {
            break;
        }
        if start + files.len() < first {
            continue;
        }
        let group = report.groups.get(i);
        let entry = &report.items[files.start];
        let mut name = entry.key.kind.label().to_owned();
        if let Some(base) = &entry.comparison {
            name.push_str(" · ");
            name.push_str(&clean(&base.label));
        }
        if start <= first && group.is_some() {
            // The repository header has scrolled off the top.
            heading(
                f,
                layout,
                app,
                strip(layout.right, 2),
                i,
                (start < first).then_some(entry.key.kind.label()),
            );
        }
        if visible.contains(&start) || group.is_none() {
            let area = if start < first {
                strip(layout.right, 2)
            } else {
                strip(body, (start - first) as u16)
            };
            row(
                f,
                area,
                0,
                format!("  {name}  {}", files.len()).fg(p.muted).bold(),
            );
        }
        for line in (start + 1).max(first)..(start + 1 + files.len()).min(visible.end) {
            let index = files.start + (line - start - 1);
            let path = &report.items[index].key.path;
            let relative = group
                .and_then(|g| path.strip_prefix(&g.dir).ok())
                .unwrap_or(path);
            file(
                f,
                layout,
                app,
                strip(body, (line - first) as u16),
                index,
                relative,
            );
        }
    }
}

fn file(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect, index: usize, path: &Path) {
    let w = app.current();
    let p = theme::get();
    let marked = app.focus_right && index == w.change;
    if marked {
        paint(f, area, p.selected);
    }
    let color = if marked { p.mint } else { p.text };
    let marker = if marked { "› " } else { "  " };
    let status = &w.changes.items[index].status;
    let ink = match status.trim() {
        "D" | "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => p.red,
        "A" | "??" => p.mint,
        _ => p.gold,
    };
    row(
        f,
        area,
        0,
        Line::from(vec![
            marker.fg(color),
            format!("{status}  ").fg(ink),
            clean(&path.to_string_lossy()).fg(color),
        ]),
    );
    layout.add(area, Action::Open(index));
}
