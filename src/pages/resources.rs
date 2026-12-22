//! Processor and memory of what runs, and the disk use of worktrees.
use crate::app::command;
use crate::{
    Action, App,
    app::{
        ResourceAction,
        resources::{Item, Row, Sort},
    },
    resources::{MEMORY, alert::KINDS, size},
    sessions::clean,
    theme,
    ui::{Layout, cut, document::beginning, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

/// The widths of the numbers. A narrow pane keeps more for the names.
fn widths(area: Rect) -> (u16, u16) {
    if area.width < 40 { (5, 8) } else { (7, 9) }
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, crumb: Rect) -> Rect {
    let keys = app.show_keys() && crumb.width >= 60;
    let mut end = crumb.width;
    let measuring = app.resources.walk.is_some();
    let measure = match measuring {
        true => (String::new(), "Stop measuring", ResourceAction::Stop),
        false => (
            command::resources::MEASURE.key(),
            "Measure disk",
            ResourceAction::Measure,
        ),
    };
    let mut buttons = vec![
        (command::resources::END.key(), "End…", ResourceAction::End),
        measure,
    ];
    if app.resource_worktree() {
        buttons[0] = (String::new(), "Remove…", ResourceAction::Remove);
    }
    for (key, label, action) in buttons {
        let key = if keys { key.as_str() } else { "" };
        let extra = if key.is_empty() {
            0
        } else {
            2 + key.width() as u16
        };
        let width = label.width() as u16 + 2 + extra;
        if end < width {
            break;
        }
        end -= width;
        layout.shortcut(
            f,
            cut(crumb, end, width),
            key,
            label,
            false,
            Action::Resources(action),
        );
    }
    cut(crumb, 0, end)
}

fn percent(cpu: f32) -> String {
    match cpu {
        ..9.95 => format!("{cpu:.1}%"),
        _ => format!("{cpu:.0}%"),
    }
}

/// The alerts, what is left of the memory, and what just happened.
fn head(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) -> u16 {
    let p = theme::get();
    let mut y = 0;
    for kind in KINDS {
        let Some(short) = app.resources.alerts.get(kind) else {
            continue;
        };
        let line = strip(area, y);
        let place = short.place.as_ref().map_or(String::new(), |path| {
            format!(" for {}", clean(&path.to_string_lossy()))
        });
        let text = format!(
            "{} is short: {} of {} left{place}",
            kind.word(),
            size(short.space.free),
            size(short.space.total)
        );
        let room = line.width.saturating_sub(9);
        row(f, line, 0, beginning(&text, room).fg(p.gold).bold());
        let action = Action::Resources(ResourceAction::Dismiss(kind));
        layout.button(f, cut(line, room, 9), "Dismiss", false, action);
        y += 1;
    }
    let line = strip(area, y);
    let text = match (&app.resources.message, &app.resources.sample) {
        _ if app.resources.ending() => "Ending…".fg(p.muted),
        (Some(Ok(text)), _) => text.clone().fg(p.mint),
        (Some(Err(text)), _) => text.clone().fg(p.red),
        (None, None) => "Measuring…".fg(p.muted),
        (None, Some(Err(e))) => e.clone().fg(p.gold),
        (None, Some(Ok(sample))) => {
            let mut text = match sample.memory {
                Some(m) => format!("{} of {} memory free", size(m.free), size(m.total)),
                None => String::new(),
            };
            text += &format!(" · 100% is one of {} processors", sample.processors);
            text.fg(p.muted)
        }
    };
    let text = Span::styled(beginning(&text.content, line.width), text.style);
    row(f, line, 0, text);
    y + 1
}

fn columns(f: &mut Frame, layout: &mut Layout, app: &App, line: Rect) {
    let p = theme::get();
    row(f, line, 0, "  Running".fg(p.muted));
    let (cpu, bytes) = widths(line);
    let at = line.width.saturating_sub(cpu + bytes);
    for (label, sort, x, width) in [
        ("CPU", Sort::Cpu, at, cpu),
        ("Memory", Sort::Memory, at + cpu, bytes),
    ] {
        let on = app.resources.sort == sort;
        let area = cut(line, x, width);
        let ink = if on { p.mint } else { p.muted };
        let mark = if on { "↓" } else { "" };
        row(
            f,
            area,
            0,
            Line::from(format!("{mark}{label}").fg(ink)).right_aligned(),
        );
        layout.add(area, Action::Resources(ResourceAction::Sort(sort)));
    }
}

fn entry(f: &mut Frame, area: Rect, item: &Row, on: bool) {
    let p = theme::get();
    if on {
        paint(f, area, p.selected);
    }
    let mark = match item.open {
        Some(true) => "▾ ",
        Some(false) => "▸ ",
        None => "  ",
    };
    let indent = if item.inner { "  " } else { "" };
    let ink = match (on, item.inner) {
        (true, _) => p.mint,
        (_, true) => p.muted,
        _ => p.text,
    };
    let (wide_cpu, wide_bytes) = widths(area);
    let numbers = match item.item {
        Item::Worktree(_) | Item::Built(_) => wide_bytes,
        _ => wide_cpu + wide_bytes,
    };
    let room = area.width.saturating_sub(numbers + 1);
    // A narrow row is for the name alone.
    let taken = (indent.len() + 2) as u16;
    let share = if room < 24 { 0 } else { (room - taken) / 2 };
    let detail = beginning(&item.detail, share);
    let left = room.saturating_sub(taken + detail.width() as u16 + 2);
    let name = beginning(&item.name, left);
    let line = Line::from(vec![
        indent.into(),
        mark.fg(p.mint),
        name.fg(ink),
        "  ".into(),
        detail.fg(p.muted),
    ]);
    row(f, cut(area, 0, room), 0, line);
    if let Some(cpu) = item.cpu {
        let cell = cut(
            area,
            area.width.saturating_sub(wide_cpu + wide_bytes),
            wide_cpu,
        );
        let hot = if cpu >= 90.0 { p.gold } else { p.text };
        row(f, cell, 0, Line::from(percent(cpu).fg(hot)).right_aligned());
    }
    let cell = cut(area, area.width.saturating_sub(wide_bytes), wide_bytes);
    let bytes = item.bytes.map_or("–".into(), size);
    row(f, cell, 0, Line::from(bytes.fg(p.text)).right_aligned());
}

fn disk_heading(app: &App) -> String {
    match &app.resources.walk {
        Some(walk) => format!("Worktrees · {} of {}…", app.resources.walked, walk.count),
        None => "Worktrees on disk".into(),
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    if area.height < 4 || area.width < 20 {
        return;
    }
    let p = theme::get();
    let top = head(f, layout, app, area);
    columns(f, layout, app, strip(area, top));
    let list = Rect::new(
        area.x,
        area.y + top + 1,
        area.width,
        area.height.saturating_sub(top + 1),
    );
    let rows = app.resource_rows();
    let first_disk = rows
        .iter()
        .position(|r| matches!(r.item, Item::Worktree(_)));
    // The heading of the worktrees and the note at the end are rows too.
    let measuring = app.resources.walk.is_some();
    let heading = first_disk.or(measuring.then_some(rows.len()));
    let whole = matches!(&app.resources.sample, Some(Ok(s)) if s.whole());
    let note = match whole {
        true => "  Memory: some programs count shared pages in full".into(),
        false => format!("  Memory: {MEMORY}"),
    };
    let count = rows.len() + usize::from(heading.is_some()) * 2 + 2;
    let line_of = |i: usize| match heading {
        Some(h) if i >= h => i + 2,
        _ => i,
    };
    let index = line_of(app.resources.list.index);
    let first = app
        .resources
        .list
        .first_of(count, list.height.into(), index);
    for (r, line) in list.rows().zip(first..count) {
        if heading.is_some_and(|h| line == h) {
            continue;
        }
        if heading.is_some_and(|h| line == h + 1) {
            row(f, r, 0, format!("  {}", disk_heading(app)).fg(p.muted));
            continue;
        }
        let i = match heading {
            Some(h) if line > h => line - 2,
            _ => line,
        };
        let Some(item) = rows.get(i) else {
            if line == count - 1 && !app.resources.processes().is_empty() {
                row(f, r, 0, beginning(&note, r.width).fg(p.muted));
            }
            continue;
        };
        let on = i == app.resources.list.index;
        entry(f, r, item, on);
        if !matches!(item.item, Item::Built(_)) {
            layout.add(r, Action::Resources(ResourceAction::Row(i)));
        }
    }
}
